//! The legacy transport, for Xcode 26 and earlier.
//!
//! The message layout and the SimulatorKit signatures were reverse-engineered by Meta's idb
//! (MIT, see THIRD-PARTY-NOTICES.md).

use std::{
    ffi::{CStr, c_char, c_void},
    mem, ptr,
    sync::mpsc,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use block2::{Block, ManualBlockEncoding, RcBlock};
use objc2::{
    ffi, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject, Bool, Sel},
    sel,
};
use rsim_protocol::{Point, TouchPhase};

use super::{TouchEvent, Transport};
use crate::simulator::{self, describe, error_text, guard};

const ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// The guest's digitizer service.
const DIGITIZER_TARGET: u32 = 0x32;
/// The guest's service for hardware buttons, and the home button in it.
const BUTTONS_TARGET: i32 = 0x33;
const HOME_BUTTON: i32 = 0;

// Offsets into an IndigoMessage, whose structs are packed to 4 bytes.
const INNER_SIZE: usize = 0x18;
const EVENT_TYPE: usize = 0x1c;
const PAYLOAD: usize = 0x20;
const TIMESTAMP: usize = 0x24;
const TOUCH: usize = 0x30;
const TOUCH_X: usize = 0x3c;
const TOUCH_Y: usize = 0x44;
const TOUCH_SIZE: usize = 0x70;
const PAYLOAD_SIZE: usize = 0x90;
const MESSAGE_SIZE: usize = PAYLOAD + 2 * PAYLOAD_SIZE;
/// Where the messages that SimulatorKit builds repeat the first finger, and where they have the
/// second one. They are further apart than in the ones built here.
const BUILT_SUMMARY: usize = 0xA0;
const BUILT_SECOND: usize = 0x140;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

type MouseMessageFn =
    unsafe extern "C" fn(*mut CGPoint, *mut CGPoint, u32, usize, CGSize, u32) -> *mut u8;
type ButtonMessageFn = unsafe extern "C" fn(i32, i32, i32) -> *mut u8;
/// Takes the number of the key and the direction.
type KeyMessageFn = unsafe extern "C" fn(i32, i32) -> *mut u8;
type Completion = Block<dyn Fn(*mut AnyObject)>;
type SendFn = unsafe extern "C-unwind" fn(
    *const AnyObject,
    Sel,
    *mut c_void,
    Bool,
    *const AnyObject,
    *const Completion,
);

unsafe extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn mach_absolute_time() -> u64;
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut AnyObject;
}

struct ErrorCallback;

// SAFETY: the encoding of `void (^)(NSError *)`.
unsafe impl ManualBlockEncoding for ErrorCallback {
    type Arguments = (*mut AnyObject,);
    type Return = ();
    const ENCODING_CSTR: &'static CStr = cr#"v16@?0@"NSError"8"#;
}

pub struct Indigo {
    client: Retained<AnyObject>,
    queue: Retained<AnyObject>,
    mouse_message: MouseMessageFn,
    button_message: ButtonMessageFn,
    key_message: KeyMessageFn,
    ack_sender: mpsc::Sender<Option<String>>,
    acks: mpsc::Receiver<Option<String>>,
    pending: u32,
}

impl Indigo {
    pub fn connect(device: &AnyObject) -> Result<Self> {
        let kit = simulator::load_simulator_kit()?;
        let mouse_symbol = kit.symbol(c"IndigoHIDMessageForMouseNSEvent")?;
        let button_symbol = kit.symbol(c"IndigoHIDMessageForButton")?;
        let key_symbol = kit.symbol(c"IndigoHIDMessageForKeyboardArbitrary")?;
        // SAFETY: the signatures are the ones SimulatorKit uses for these functions.
        let (mouse_message, button_message, key_message) = unsafe {
            (
                mem::transmute::<*mut c_void, MouseMessageFn>(mouse_symbol),
                mem::transmute::<*mut c_void, ButtonMessageFn>(button_symbol),
                mem::transmute::<*mut c_void, KeyMessageFn>(key_symbol),
            )
        };

        // Swift classes are registered under their mangled name.
        let class = AnyClass::get(c"_TtC12SimulatorKit24SimDeviceLegacyHIDClient").context(
            "SimulatorKit has no SimDeviceLegacyHIDClient; this Xcode may be unsupported",
        )?;
        // SAFETY: alloc/init with the selector and types idb uses; the error slot starts out null.
        let client = unsafe {
            let mut error: *mut AnyObject = ptr::null_mut();
            let allocated: Allocated<AnyObject> = msg_send![class, alloc];
            let client: Option<Retained<AnyObject>> =
                msg_send![allocated, initWithDevice: device, error: &mut error];
            client.ok_or_else(|| describe(error, "could not open the simulator's HID client"))?
        };
        // SAFETY: the label is a valid C string and null attributes mean a serial queue. Dispatch
        // queues are Objective-C objects, returned with a +1 reference.
        let queue = unsafe {
            Retained::from_raw(dispatch_queue_create(c"rsim.indigo".as_ptr(), ptr::null()))
        }
        .context("could not create a dispatch queue")?;
        let (ack_sender, acks) = mpsc::channel();
        Ok(Self {
            client,
            queue,
            mouse_message,
            button_message,
            key_message,
            ack_sender,
            acks,
            pending: 0,
        })
    }

    /// Collects the acknowledgements that have arrived, without waiting for more.
    fn check_acks(&mut self) -> Result<()> {
        while let Ok(ack) = self.acks.try_recv() {
            self.pending -= 1;
            if let Some(text) = ack {
                bail!("the simulator rejected an event: {text}");
            }
        }
        Ok(())
    }

    /// Sends a message and takes ownership of it.
    ///
    /// # Safety
    /// `message` must be a complete IndigoMessage in a `malloc` buffer.
    unsafe fn deliver(&mut self, message: *mut u8) -> Result<()> {
        let acks = self.ack_sender.clone();
        let completion =
            RcBlock::with_encoding::<_, _, _, ErrorCallback>(move |error: *mut AnyObject| {
                // SAFETY: the client passes null or an NSError that lives for this call.
                let _ = acks.send(unsafe { error_text(error) });
            });
        // SAFETY: the selector takes exactly these arguments. It is called directly because
        // msg_send! rejects a void pointer where the method declares its private struct.
        // The client owns the message from here on (freeWhenDone) and copies the block.
        unsafe {
            let send: SendFn = mem::transmute(ffi::objc_msgSend as unsafe extern "C-unwind" fn());
            guard("sending an event", || {
                send(
                    Retained::as_ptr(&self.client),
                    sel!(sendWithMessage:freeWhenDone:completionQueue:completion:),
                    message.cast(),
                    Bool::YES,
                    Retained::as_ptr(&self.queue),
                    RcBlock::as_ptr(&completion),
                )
            })?;
        }
        self.pending += 1;
        Ok(())
    }

    /// Builds a message with two fingers in a `malloc` buffer that the caller owns.
    fn pair_message(&self, phase: TouchPhase, first: Point, second: Point) -> Result<*mut u8> {
        let place = |at: Point| CGPoint {
            x: at.x(),
            y: at.y(),
        };
        let unit = CGSize {
            width: 1.0,
            height: 1.0,
        };
        // SAFETY: with two points, SimulatorKit returns a malloc'd message with three payloads,
        // which covers the coordinates written here.
        unsafe {
            let message = (self.mouse_message)(
                &mut place(first),
                &mut place(second),
                DIGITIZER_TARGET,
                direction(phase),
                unit,
                0,
            );
            ensure!(
                !message.is_null(),
                "SimulatorKit did not build a touch message"
            );
            for (payload, at) in [(0, first), (BUILT_SUMMARY, first), (BUILT_SECOND, second)] {
                write(message, payload + TOUCH_X, at.x());
                write(message, payload + TOUCH_Y, at.y());
            }
            Ok(message)
        }
    }

    /// Builds a single-touch message in a `malloc` buffer that the caller owns.
    ///
    /// SimulatorKit only builds multi-touch messages, so its contact is copied into a
    /// single-touch envelope.
    fn message(&self, event: TouchEvent) -> Result<*mut u8> {
        let mut point = CGPoint {
            x: event.at.x(),
            y: event.at.y(),
        };
        // The point is already a ratio, so the builder divides it by a unit size.
        let unit = CGSize {
            width: 1.0,
            height: 1.0,
        };
        // SAFETY: the builder returns a malloc'd message of at least 0xC0 bytes, which covers the
        // contact read here. All other accesses stay inside the MESSAGE_SIZE bytes of `message`.
        unsafe {
            let source = (self.mouse_message)(
                &mut point,
                ptr::null_mut(),
                DIGITIZER_TARGET,
                direction(event.phase),
                unit,
                0,
            );
            ensure!(
                !source.is_null(),
                "SimulatorKit did not build a touch message"
            );
            let message = calloc(1, MESSAGE_SIZE).cast::<u8>();
            if message.is_null() {
                free(source.cast());
                bail!("out of memory");
            }
            write(message, INNER_SIZE, PAYLOAD_SIZE as u32);
            write(message, EVENT_TYPE, 2u8); // single touch
            write(message, PAYLOAD, 0xBu32); // digitizer event
            write(message, TIMESTAMP, mach_absolute_time());
            ptr::copy_nonoverlapping(source.add(TOUCH), message.add(TOUCH), TOUCH_SIZE);
            free(source.cast());
            write(message, TOUCH_X, event.at.x());
            write(message, TOUCH_Y, event.at.y());

            // The contact is repeated in a second payload, marked by its first two fields.
            ptr::copy_nonoverlapping(
                message.add(PAYLOAD),
                message.add(PAYLOAD + PAYLOAD_SIZE),
                PAYLOAD_SIZE,
            );
            write(message, TOUCH + PAYLOAD_SIZE, 1u32);
            write(message, TOUCH + PAYLOAD_SIZE + 4, 2u32);
            Ok(message)
        }
    }
}

/// A movement is another "down" for the same contact.
fn direction(phase: TouchPhase) -> usize {
    if phase == TouchPhase::Ended { 2 } else { 1 }
}

/// # Safety
/// `offset..offset + size_of::<T>()` must be inside the buffer at `base`.
unsafe fn write<T>(base: *mut u8, offset: usize, value: T) {
    // SAFETY: guaranteed by the caller; the write does not need alignment.
    unsafe { base.add(offset).cast::<T>().write_unaligned(value) }
}

impl Transport for Indigo {
    fn send(&mut self, event: TouchEvent) -> Result<()> {
        self.check_acks()?;
        let message = match event.second {
            Some(second) => self.pair_message(event.phase, event.at, second)?,
            None => self.message(event)?,
        };
        // SAFETY: both build a complete one.
        unsafe { self.deliver(message) }
    }

    fn press_home(&mut self) -> Result<()> {
        self.check_acks()?;
        for direction in [1, 2] {
            // SAFETY: SimulatorKit returns a complete message in a malloc buffer.
            unsafe {
                let message = (self.button_message)(HOME_BUTTON, direction, BUTTONS_TARGET);
                ensure!(
                    !message.is_null(),
                    "SimulatorKit did not build a button message"
                );
                self.deliver(message)?;
            }
        }
        Ok(())
    }

    fn send_key(&mut self, usage: u8, pressed: bool) -> Result<()> {
        self.check_acks()?;
        // SAFETY: SimulatorKit returns a complete message in a malloc buffer.
        unsafe {
            let message = (self.key_message)(usage.into(), if pressed { 1 } else { 2 });
            ensure!(
                !message.is_null(),
                "SimulatorKit did not build a key message"
            );
            self.deliver(message)
        }
    }

    fn flush(&mut self) -> Result<()> {
        let mut failure = None;
        while self.pending > 0 {
            let ack = self
                .acks
                .recv_timeout(ACK_TIMEOUT)
                .context("the simulator did not acknowledge an event")?;
            self.pending -= 1;
            failure = failure.or(ack);
        }
        match failure {
            Some(text) => bail!("the simulator rejected an event: {text}"),
            None => Ok(()),
        }
    }
}
