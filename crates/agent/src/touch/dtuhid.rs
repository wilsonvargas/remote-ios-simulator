//! The transport for Xcode 27 and later: XPC messages to `dtuhidd` inside the simulator.
//!
//! The service, its messages and the way to reach it were reverse-engineered by Meta's idb
//! (MIT, see THIRD-PARTY-NOTICES.md).

use std::{
    ffi::{CStr, c_char, c_void},
    mem, ptr,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use block2::{Block, RcBlock};
use objc2::{msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::NSString;
use rsim_protocol::{Point, TouchPhase};

use super::{TouchEvent, Transport};
use crate::simulator::{Library, describe};

const SERVICE: &CStr = c"com.apple.coredevice.feature.remote.hid.digitizer";
/// `dtuhidd` starts on demand and launchd throttles its restarts, so early attempts can fail.
const ATTEMPTS: u32 = 5;
const REPLY_TIMEOUT: Duration = Duration::from_secs(4);
const RETRY_DELAY: Duration = Duration::from_secs(4);
/// Time the daemon needs after its first reply to open the touch device.
const WARM_UP: Duration = Duration::from_millis(200);
/// Time for sent events to reach the guest before the connection closes.
const DRAIN: Duration = Duration::from_millis(80);

/// XPC objects are Objective-C objects.
type Xpc = *mut AnyObject;
type Handler = Block<dyn Fn(Xpc)>;

unsafe extern "C" {
    static _xpc_type_error: c_void;

    fn xpc_get_type(object: Xpc) -> *const c_void;
    fn xpc_dictionary_create(keys: *const *const c_char, values: *const Xpc, count: usize) -> Xpc;
    fn xpc_dictionary_set_bool(dictionary: Xpc, key: *const c_char, value: bool);
    fn xpc_dictionary_set_double(dictionary: Xpc, key: *const c_char, value: f64);
    fn xpc_dictionary_set_string(dictionary: Xpc, key: *const c_char, value: *const c_char);
    fn xpc_dictionary_set_uint64(dictionary: Xpc, key: *const c_char, value: u64);
    fn xpc_dictionary_set_value(dictionary: Xpc, key: *const c_char, value: Xpc);
    fn xpc_connection_set_event_handler(connection: Xpc, handler: *const Handler);
    fn xpc_connection_resume(connection: Xpc);
    fn xpc_connection_cancel(connection: Xpc);
    fn xpc_connection_send_message(connection: Xpc, message: Xpc);
    fn xpc_connection_send_message_with_reply(
        connection: Xpc,
        message: Xpc,
        queue: *mut AnyObject,
        handler: *const Handler,
    );
    fn xpc_connection_send_barrier(connection: Xpc, barrier: *const Block<dyn Fn()>);
}

type EndpointFromPort = unsafe extern "C" fn(u32, u64, u64) -> Xpc;
type ConnectionFromEndpoint = unsafe extern "C" fn(Xpc) -> Xpc;
type EnableSimToHost = unsafe extern "C" fn(Xpc);

/// An XPC dictionary under construction.
///
/// SAFETY, for every setter: the dictionary is alive, keys and strings are valid C strings, and
/// XPC copies or retains what it is given.
struct Dict(Retained<AnyObject>);

impl Dict {
    fn new() -> Self {
        // SAFETY: creates an empty dictionary, returned with a +1 reference.
        let dictionary =
            unsafe { Retained::from_raw(xpc_dictionary_create(ptr::null(), ptr::null(), 0)) };
        Self(dictionary.expect("xpc_dictionary_create returned null"))
    }

    fn raw(&self) -> Xpc {
        Retained::as_ptr(&self.0).cast_mut()
    }

    fn bool(self, key: &CStr, value: bool) -> Self {
        unsafe { xpc_dictionary_set_bool(self.raw(), key.as_ptr(), value) };
        self
    }

    fn double(self, key: &CStr, value: f64) -> Self {
        unsafe { xpc_dictionary_set_double(self.raw(), key.as_ptr(), value) };
        self
    }

    fn string(self, key: &CStr, value: &CStr) -> Self {
        unsafe { xpc_dictionary_set_string(self.raw(), key.as_ptr(), value.as_ptr()) };
        self
    }

    fn uint(self, key: &CStr, value: u64) -> Self {
        unsafe { xpc_dictionary_set_uint64(self.raw(), key.as_ptr(), value) };
        self
    }

    fn dict(self, key: &CStr, value: &Dict) -> Self {
        unsafe { xpc_dictionary_set_value(self.raw(), key.as_ptr(), value.raw()) };
        self
    }
}

fn envelope(message_type: &CStr, is_barrier: bool, payload: &Dict) -> Dict {
    Dict::new()
        .string(c"messageType", message_type)
        .bool(c"isBarrier", is_barrier)
        .string(c"featureIdentifier", SERVICE)
        .dict(c"payload", payload)
}

fn touch_message(phase: TouchPhase, at: Point) -> Dict {
    let event_type = match phase {
        TouchPhase::Began => 0,
        TouchPhase::Moved => 1,
        TouchPhase::Ended => 2,
    };
    let point = Dict::new().double(c"x", at.x()).double(c"y", at.y());
    let payload = Dict::new()
        .dict(c"pointOne", &point)
        .uint(c"eventType", event_type)
        .uint(c"edge", 0)
        .uint(c"target", 0);
    envelope(c"IndigoDigitizerEvent", false, &payload)
}

/// The home button, which HID calls Menu, going down or up.
fn home_message(pressed: bool) -> Dict {
    let payload = Dict::new()
        .uint(c"usagePage", 0x0C)
        .uint(c"usageCode", 0x40)
        .uint(c"state", if pressed { 1 } else { 2 });
    envelope(c"IndigoButtonEvent", false, &payload)
}

/// A key going down or up. The keyboard on the screen stays there, because for the simulator these
/// keys do not come from a physical one.
fn key_message(usage: u8, pressed: bool, is_barrier: bool) -> Dict {
    let payload = Dict::new()
        .uint(c"usageCode", usage.into())
        .uint(c"state", if pressed { 1 } else { 2 });
    envelope(c"IndigoKeyboardButtonEvent", is_barrier, &payload)
}

/// A release of key 0, which means "no key", marked so that the daemon replies to it.
fn probe_message() -> Dict {
    key_message(0, false, true)
}

fn is_error(object: Xpc) -> bool {
    // SAFETY: XPC hands its handlers valid objects; only the address of the type is used.
    unsafe { xpc_get_type(object) == &raw const _xpc_type_error }
}

pub struct Dtuhid {
    connection: Retained<AnyObject>,
    /// How many times the connection failed. The daemon forgets the current touch when it does.
    errors: Arc<AtomicU32>,
    seen_errors: u32,
}

impl Dtuhid {
    pub fn connect(device: &AnyObject) -> Result<Self> {
        let mut attempt = 1;
        loop {
            let connection = Self::open(device)?;
            match connection.probe() {
                Ok(()) => return Ok(connection),
                Err(error) if attempt == ATTEMPTS => {
                    return Err(error.context(format!("dtuhidd did not answer {ATTEMPTS} times")));
                }
                Err(error) => eprintln!("attempt {attempt} of {ATTEMPTS}: {error:#}; retrying"),
            }
            attempt += 1;
            thread::sleep(RETRY_DELAY);
        }
    }

    fn open(device: &AnyObject) -> Result<Self> {
        let process = Library::process()?;
        let endpoint_from_port = process.symbol(c"xpc_endpoint_create_mach_port_4sim")?;
        let connection_from_endpoint = process.symbol(c"xpc_connection_create_from_endpoint")?;
        let enable_sim_to_host = process.symbol(c"xpc_connection_enable_sim2host_4sim")?;

        let errors = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&errors);
        let handler = RcBlock::new(move |object: Xpc| {
            if is_error(object) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        });

        // SAFETY: the signatures are the ones idb uses for these private functions. Both create
        // functions return a +1 reference, and the endpoint takes over the port's send right.
        // The handler is set before the connection is resumed, as XPC requires, and XPC copies it.
        unsafe {
            let endpoint_from_port: EndpointFromPort = mem::transmute(endpoint_from_port);
            let connection_from_endpoint: ConnectionFromEndpoint =
                mem::transmute(connection_from_endpoint);
            let enable_sim_to_host: EnableSimToHost = mem::transmute(enable_sim_to_host);

            let service = NSString::from_str(&SERVICE.to_string_lossy());
            let mut error: *mut AnyObject = ptr::null_mut();
            let port: u32 = msg_send![device, lookup: &*service, error: &mut error];
            if port == 0 {
                return Err(describe(
                    error,
                    "the simulator has no dtuhidd touch service",
                ));
            }
            let endpoint = Retained::from_raw(endpoint_from_port(port, 0, 0))
                .context("could not create the XPC endpoint")?;
            let connection = connection_from_endpoint(Retained::as_ptr(&endpoint).cast_mut());
            let connection =
                Retained::from_raw(connection).context("could not create the XPC connection")?;
            let raw = Retained::as_ptr(&connection).cast_mut();
            enable_sim_to_host(raw);
            xpc_connection_set_event_handler(raw, RcBlock::as_ptr(&handler));
            xpc_connection_resume(raw);
            Ok(Self {
                connection,
                errors,
                seen_errors: 0,
            })
        }
    }

    fn raw(&self) -> Xpc {
        Retained::as_ptr(&self.connection).cast_mut()
    }

    /// Checks that a daemon is answering. Sends to one that cannot run report no error at all.
    fn probe(&self) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        let handler = RcBlock::new(move |reply: Xpc| {
            let _ = sender.send(is_error(reply));
        });
        // SAFETY: the connection is resumed; XPC retains the message and copies the block. A null
        // queue means the default one.
        unsafe {
            xpc_connection_send_message_with_reply(
                self.raw(),
                probe_message().raw(),
                ptr::null_mut(),
                RcBlock::as_ptr(&handler),
            );
        }
        match receiver.recv_timeout(REPLY_TIMEOUT) {
            Ok(false) => {
                thread::sleep(WARM_UP);
                Ok(())
            }
            Ok(true) => bail!("the connection to dtuhidd failed"),
            Err(_) => bail!("dtuhidd did not answer in {REPLY_TIMEOUT:?}"),
        }
    }

    fn check_connection(&self) -> Result<()> {
        ensure!(
            self.errors.load(Ordering::SeqCst) == self.seen_errors,
            "dtuhidd was interrupted during the gesture"
        );
        Ok(())
    }

    fn send_message(&self, message: &Dict) {
        // SAFETY: the connection is resumed and XPC retains the message.
        unsafe { xpc_connection_send_message(self.raw(), message.raw()) };
    }
}

impl Transport for Dtuhid {
    fn send(&mut self, event: TouchEvent) -> Result<()> {
        if event.phase == TouchPhase::Began {
            self.seen_errors = self.errors.load(Ordering::SeqCst);
        }
        self.check_connection()?;
        self.send_message(&touch_message(event.phase, event.at));
        Ok(())
    }

    fn press_home(&mut self) -> Result<()> {
        self.send_message(&home_message(true));
        self.send_message(&home_message(false));
        Ok(())
    }

    fn send_key(&mut self, usage: u8, pressed: bool) -> Result<()> {
        self.send_message(&key_message(usage, pressed, false));
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        let barrier = RcBlock::new(move || {
            let _ = sender.send(());
        });
        // SAFETY: the connection is resumed and XPC copies the block.
        unsafe { xpc_connection_send_barrier(self.raw(), RcBlock::as_ptr(&barrier)) };
        receiver
            .recv_timeout(REPLY_TIMEOUT)
            .context("XPC did not send the touches")?;
        thread::sleep(DRAIN);
        self.check_connection()
    }
}

impl Drop for Dtuhid {
    fn drop(&mut self) {
        // SAFETY: the connection was resumed, so it may be cancelled and released.
        unsafe { xpc_connection_cancel(self.raw()) };
    }
}
