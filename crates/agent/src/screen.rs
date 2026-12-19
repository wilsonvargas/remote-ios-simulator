//! Reads the simulator's screen straight from CoreSimulator.
//!
//! CoreSimulator shares the surface that the simulator draws into, so this needs neither the
//! Simulator app nor the Screen Recording permission. The private protocols used here were
//! reverse-engineered by Meta's idb (MIT, see THIRD-PARTY-NOTICES.md).

use std::{
    ffi::{CStr, c_char, c_void},
    ptr,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use block2::{ManualBlockEncoding, RcBlock};
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, AnyProtocol, Sel},
    sel,
};
use objc2_foundation::{NSArray, NSUUID};

use crate::simulator::guard;

const MAIN_DISPLAY: u16 = 0;

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut AnyObject;
}

/// An `IOSurface` with the contents of the screen.
#[derive(Clone)]
pub struct Surface(Retained<AnyObject>);

// SAFETY: IOSurface is thread-safe, and so is retaining it.
unsafe impl Send for Surface {}

impl Surface {
    /// Accepts only real IOSurface objects, since old versions of CoreSimulator sent other things.
    ///
    /// # Safety
    /// `object` must be null or a valid object.
    unsafe fn new(object: *mut AnyObject) -> Option<Self> {
        let class = AnyClass::get(c"IOSurface")?;
        // SAFETY: guaranteed by the caller.
        unsafe {
            let object = Retained::retain(object)?;
            let is_surface: bool = msg_send![&*object, isKindOfClass: class];
            is_surface.then_some(Self(object))
        }
    }

    pub fn as_ptr(&self) -> *const c_void {
        Retained::as_ptr(&self.0).cast()
    }
}

#[derive(Default)]
struct State {
    surface: Option<Surface>,
    /// Counts presented frames and surface changes.
    version: u64,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        change(&mut state);
        state.version += 1;
        drop(state);
        self.changed.notify_one();
    }
}

/// The main display of a simulator. CoreSimulator keeps reporting to it until the process ends.
pub struct Screen {
    shared: Arc<Shared>,
    _display: Retained<AnyObject>,
}

impl Screen {
    pub fn attach(device: &AnyObject) -> Result<Self> {
        let display = main_display(device)?;
        let shared = Arc::<Shared>::default();
        // Registered before the first read, so that no change is missed in between.
        register(&display, &shared)?;
        let surface = read_surface(&display);
        if let Some(surface) = surface {
            shared.update(|state| {
                state.surface.get_or_insert(surface);
            });
        }
        Ok(Self {
            shared,
            _display: display,
        })
    }

    /// Waits for a frame newer than `seen` and records it there. Returns `None` after `timeout`.
    pub fn next(&self, seen: &mut u64, timeout: Option<Duration>) -> Option<Surface> {
        let waiting = |state: &mut State| state.version == *seen || state.surface.is_none();
        let state = self.shared.lock();
        let state = match timeout {
            Some(timeout) => {
                self.shared
                    .changed
                    .wait_timeout_while(state, timeout, waiting)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self
                .shared
                .changed
                .wait_while(state, waiting)
                .unwrap_or_else(PoisonError::into_inner),
        };
        if state.version == *seen {
            return None;
        }
        let surface = state.surface.clone()?;
        *seen = state.version;
        Some(surface)
    }
}

fn main_display(device: &AnyObject) -> Result<Retained<AnyObject>> {
    let renderable = protocol(c"SimDisplayIOSurfaceRenderable")?;
    let display_state = protocol(c"SimDisplayDescriptorState")?;
    // SAFETY: these selectors and types come from the class dumps, and the ones that only displays
    // have are sent after checking the protocol that declares them.
    unsafe {
        let io: Option<Retained<AnyObject>> = msg_send![device, io];
        let io = io.context("the simulator has no IO client; is it booted?")?;
        let ports: Option<Retained<NSArray<AnyObject>>> = msg_send![&*io, ioPorts];
        for port in ports.context("the simulator has no IO ports")?.iter() {
            let display: Option<Retained<AnyObject>> = msg_send![&*port, descriptor];
            let Some(display) = display else { continue };
            if !conforms(&display, renderable) || !responds(&display, sel!(state)) {
                continue;
            }
            let state: Option<Retained<AnyObject>> = msg_send![&*display, state];
            let Some(state) = state.filter(|state| conforms(state, display_state)) else {
                continue;
            };
            let class: u16 = msg_send![&*state, displayClass];
            if class == MAIN_DISPLAY {
                return Ok(display);
            }
        }
    }
    bail!("the simulator has no main display")
}

/// The surface that the display has now. Which of the properties works depends on the version of
/// CoreSimulator, and the one that does not may raise an exception.
fn read_surface(display: &AnyObject) -> Option<Surface> {
    // SAFETY: both are object properties of the protocol that the display conforms to.
    let primary = guard("reading framebufferSurface", || unsafe {
        Surface::new(msg_send![display, framebufferSurface])
    });
    if let Ok(Some(surface)) = primary {
        return Some(surface);
    }
    // SAFETY: as above.
    guard("reading ioSurface", || unsafe {
        Surface::new(msg_send![display, ioSurface])
    })
    .ok()
    .flatten()
}

fn register(display: &AnyObject, shared: &Arc<Shared>) -> Result<()> {
    if protocol(c"SimScreen").is_ok_and(|screen| conforms(display, screen)) {
        match register_screen(display, shared) {
            Ok(()) => return Ok(()),
            Err(error) => eprintln!("{error:#}; trying the older callbacks"),
        }
    }
    register_legacy(display, shared)
}

fn on_surface(shared: &Arc<Shared>) -> impl Fn(*mut AnyObject) + 'static {
    let shared = Arc::clone(shared);
    move |surface| {
        // SAFETY: CoreSimulator passes null or an object that lives for this call.
        let surface = unsafe { Surface::new(surface) };
        shared.update(|state| state.surface = surface);
    }
}

fn on_frame(shared: &Arc<Shared>) -> impl Fn() + 'static {
    let shared = Arc::clone(shared);
    move || shared.update(|_| ())
}

fn register_screen(display: &AnyObject, shared: &Arc<Shared>) -> Result<()> {
    // SAFETY: the label is a valid C string and null attributes mean a serial queue. Dispatch
    // queues are Objective-C objects, returned with a +1 reference.
    let queue =
        unsafe { Retained::from_raw(dispatch_queue_create(c"rsim.screen".as_ptr(), ptr::null())) }
            .context("could not create a dispatch queue")?;
    let token = NSUUID::new();
    let frame = RcBlock::with_encoding::<_, _, _, FrameCallback>(on_frame(shared));
    let surface = on_surface(shared);
    let surfaces = RcBlock::with_encoding::<_, _, _, SurfacesCallback>(
        move |primary: *mut AnyObject, _masked: *mut AnyObject| surface(primary),
    );
    let properties = RcBlock::with_encoding::<_, _, _, ObjectCallback>(|_: *mut AnyObject| ());
    // SAFETY: the display conforms to the protocol that declares this method, which copies the
    // blocks.
    guard("registering the screen callbacks", || unsafe {
        msg_send![
            display,
            registerScreenCallbacksWithUUID: &*token,
            callbackQueue: &*queue,
            frameCallback: &*frame,
            surfacesChangedCallback: &*surfaces,
            propertiesChangedCallback: &*properties,
        ]
    })
}

/// Older versions of CoreSimulator have separate callbacks. Some only accept the one for a single
/// surface and others the one for several, so at least one of them has to work.
fn register_legacy(display: &AnyObject, shared: &Arc<Shared>) -> Result<()> {
    let token = NSUUID::new();
    let surface = RcBlock::with_encoding::<_, _, _, ObjectCallback>(on_surface(shared));
    let frame = on_frame(shared);
    let damage = RcBlock::with_encoding::<_, _, _, ArrayCallback>(move |_: *mut AnyObject| frame());
    // SAFETY, for the three calls: the display conforms to the protocols that declare these
    // methods, which copy the blocks.
    let several: Result<()> = guard("registering the surfaces callback", || unsafe {
        msg_send![display, registerCallbackWithUUID: &*token, ioSurfacesChangeCallback: &*surface]
    });
    let single: Result<()> = guard("registering the surface callback", || unsafe {
        msg_send![display, registerCallbackWithUUID: &*token, ioSurfaceChangeCallback: &*surface]
    });
    several.or(single)?;
    guard("registering the frame callback", || unsafe {
        msg_send![display, registerCallbackWithUUID: &*token, damageRectanglesCallback: &*damage]
    })
}

/// Declares the type signature of a callback. The display is a proxy for an object in another
/// process, and it needs the signature to know which arguments to pass.
macro_rules! callback {
    ($name:ident, $arguments:ty, $encoding:literal) => {
        struct $name;

        // SAFETY: the encoding is the one clang gives to a block with these arguments.
        unsafe impl ManualBlockEncoding for $name {
            type Arguments = $arguments;
            type Return = ();
            const ENCODING_CSTR: &'static CStr = $encoding;
        }
    };
}

callback!(FrameCallback, (), c"v8@?0");
callback!(ObjectCallback, (*mut AnyObject,), c"v16@?0@8");
callback!(ArrayCallback, (*mut AnyObject,), cr#"v16@?0@"NSArray"8"#);
callback!(
    SurfacesCallback,
    (*mut AnyObject, *mut AnyObject),
    c"v24@?0@8@16"
);

fn protocol(name: &CStr) -> Result<&'static AnyProtocol> {
    AnyProtocol::get(name).with_context(|| {
        format!(
            "CoreSimulator has no {} protocol; this Xcode may be unsupported",
            name.to_string_lossy()
        )
    })
}

fn conforms(object: &AnyObject, protocol: &AnyProtocol) -> bool {
    // SAFETY: every object, proxies included, implements conformsToProtocol:.
    unsafe { msg_send![object, conformsToProtocol: protocol] }
}

fn responds(object: &AnyObject, selector: Sel) -> bool {
    // SAFETY: every object, proxies included, implements respondsToSelector:.
    unsafe { msg_send![object, respondsToSelector: selector] }
}
