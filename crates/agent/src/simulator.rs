//! Loads Apple's private frameworks and finds a `SimDevice` in them.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    panic::AssertUnwindSafe,
    path::Path,
    ptr,
};

use anyhow::{Context, Result, anyhow, bail};
use objc2::{
    exception, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSArray, NSBundle, NSString, NSUUID, ns_string};

use crate::simctl;

const CORE_SIMULATOR: &str =
    "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator";
const STATE_BOOTED: u64 = 3;

const RTLD_NOW: c_int = 2;
const RTLD_GLOBAL: c_int = 8;

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

/// A dynamic library that stays loaded for the life of the process.
pub struct Library(*mut c_void);

impl Library {
    pub fn open(path: &str) -> Result<Self> {
        let c_path = CString::new(path)?;
        // SAFETY: the path is a valid C string.
        Self::checked(unsafe { dlopen(c_path.as_ptr(), RTLD_NOW | RTLD_GLOBAL) })
            .with_context(|| format!("could not load {path}"))
    }

    /// Everything already loaded in this process.
    pub fn process() -> Result<Self> {
        // SAFETY: a null path asks for the main program.
        Self::checked(unsafe { dlopen(ptr::null(), RTLD_NOW) })
    }

    fn checked(handle: *mut c_void) -> Result<Self> {
        if handle.is_null() {
            Err(last_error())
        } else {
            Ok(Self(handle))
        }
    }

    /// The address of `name`, never null. The caller gives it its type.
    pub fn symbol(&self, name: &CStr) -> Result<*mut c_void> {
        // SAFETY: the handle is open and the name is a valid C string.
        let address = unsafe { dlsym(self.0, name.as_ptr()) };
        if address.is_null() {
            bail!(
                "missing symbol {}; this Xcode may be unsupported",
                name.to_string_lossy()
            );
        }
        Ok(address)
    }
}

fn last_error() -> anyhow::Error {
    // SAFETY: dlerror returns null or a C string valid until the next dl* call on this thread.
    let message = unsafe {
        let error = dlerror();
        if error.is_null() {
            "unknown dlopen error".into()
        } else {
            CStr::from_ptr(error).to_string_lossy().into_owned()
        }
    };
    anyhow!(message)
}

pub fn developer_dir() -> Result<String> {
    if let Ok(dir) = std::env::var("DEVELOPER_DIR")
        && !dir.is_empty()
    {
        return Ok(dir);
    }
    Ok(simctl::run("xcode-select", &["-p"])?.trim().to_owned())
}

/// Xcode 27 moved SimulatorKit, so the new location is tried first.
pub fn load_simulator_kit() -> Result<Library> {
    let dir = developer_dir()?;
    let binary = "SimulatorKit.framework/SimulatorKit";
    let candidates = [
        format!("{dir}/../SharedFrameworks/{binary}"),
        format!("{dir}/Library/PrivateFrameworks/{binary}"),
    ];
    let path = candidates
        .iter()
        .find(|path| Path::new(path).exists())
        .with_context(|| format!("SimulatorKit was not found in {dir}"))?;
    Library::open(path)
}

/// The version of the loaded CoreSimulator. It is installed system-wide, so it can differ from the
/// one the selected Xcode shipped with.
pub fn core_simulator_version() -> Result<String> {
    Library::open(CORE_SIMULATOR)?;
    let class = AnyClass::get(c"SimDevice").context("CoreSimulator has no SimDevice class")?;
    // SAFETY: the class is registered with the runtime.
    let bundle = unsafe { NSBundle::bundleForClass(class) };
    let version = bundle
        .objectForInfoDictionaryKey(ns_string!("CFBundleVersion"))
        .context("CoreSimulator has no version")?;
    version
        .downcast::<NSString>()
        .map(|v| v.to_string())
        .map_err(|_| anyhow!("CoreSimulator's version is not text"))
}

/// Finds the booted `SimDevice` with this UDID.
pub fn device(udid: &str) -> Result<Retained<AnyObject>> {
    Library::open(CORE_SIMULATOR)?;
    let dir = developer_dir()?;
    // CoreSimulator raises an opaque exception when it is given a directory without Xcode.
    anyhow::ensure!(
        Path::new(&dir).join("usr/bin/simctl").exists(),
        "{dir} is not a full Xcode; select one with `sudo xcode-select -s`"
    );
    let context_class =
        AnyClass::get(c"SimServiceContext").context("CoreSimulator has no SimServiceContext")?;

    // SAFETY: these selectors and types come from CoreSimulator's class dump. The returned objects
    // are autoreleased and retained here, and the error slots start out null.
    unsafe {
        let mut error: *mut AnyObject = ptr::null_mut();
        let context: Option<Retained<AnyObject>> = msg_send![
            context_class,
            sharedServiceContextForDeveloperDir: &*NSString::from_str(&dir),
            error: &mut error,
        ];
        let context = context.ok_or_else(|| describe(error, "no SimServiceContext"))?;

        let mut error: *mut AnyObject = ptr::null_mut();
        let set: Option<Retained<AnyObject>> =
            msg_send![&*context, defaultDeviceSetWithError: &mut error];
        let set = set.ok_or_else(|| describe(error, "no default device set"))?;

        let devices: Retained<NSArray<AnyObject>> = msg_send![&*set, devices];
        for device in devices.iter() {
            let id: Retained<NSUUID> = msg_send![&*device, UDID];
            if !id.UUIDString().to_string().eq_ignore_ascii_case(udid) {
                continue;
            }
            let state: u64 = msg_send![&*device, state];
            anyhow::ensure!(state == STATE_BOOTED, "simulator {udid} is not booted");
            return Ok(device);
        }
    }
    bail!("CoreSimulator does not know the simulator {udid}")
}

/// Runs code that calls private frameworks. They report some problems by raising an Objective-C
/// exception, which would end the process if it reached the rest of the program.
pub fn guard<R>(action: &str, run: impl FnOnce() -> R) -> Result<R> {
    exception::catch(AssertUnwindSafe(run)).map_err(|raised| match raised {
        Some(raised) => anyhow!("{action}: {raised:?}"),
        None => anyhow!("{action}: unknown exception"),
    })
}

/// Turns an `NSError *` out-parameter into an error.
///
/// # Safety
/// `error` must be null or a valid `NSError`.
pub unsafe fn describe(error: *mut AnyObject, fallback: &str) -> anyhow::Error {
    // SAFETY: guaranteed by the caller.
    match unsafe { error_text(error) } {
        Some(text) => anyhow!("{fallback}: {text}"),
        None => anyhow!("{fallback}"),
    }
}

/// # Safety
/// `error` must be null or a valid `NSError`.
pub unsafe fn error_text(error: *mut AnyObject) -> Option<String> {
    // SAFETY: guaranteed by the caller; every NSError has a non-null localizedDescription.
    unsafe {
        let error = error.as_ref()?;
        let text: Retained<NSString> = msg_send![error, localizedDescription];
        Some(text.to_string())
    }
}
