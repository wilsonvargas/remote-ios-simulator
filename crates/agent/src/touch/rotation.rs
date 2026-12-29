//! Changes how the simulator believes that it is being held.
//!
//! Which of the two ways works depends on the version of iOS, and the other one does nothing. Both
//! were reverse-engineered by Meta's idb (MIT, see THIRD-PARTY-NOTICES.md).

use std::ptr;

use anyhow::{Result, ensure};
use objc2::{msg_send, runtime::AnyObject};
use objc2_foundation::ns_string;
use rsim_protocol::Orientation;

use super::dtuhid::Dtuhid;
use crate::simulator::{self, describe, guard};

/// The first 24 bytes are a `mach_msg_header_t`, and the rest is a `GSEvent`.
type Message = [u32; 28];

/// What the message says that it measures, which is what the Simulator app sends.
const MESSAGE_SIZE: u32 = 108;
/// The receiver gets a copy of the right to send.
const COPY_SEND: u32 = 0x13;
const GS_EVENT: u32 = 0x7B;
/// An orientation event that comes from the Mac.
const ORIENTATION_CHANGED: u32 = 50 | 0x2_0000;

const MACH_SEND_MSG: i32 = 1;
const MACH_SEND_TIMEOUT: i32 = 0x10;
const TIMEOUT_MS: u32 = 2000;

unsafe extern "C" {
    fn mach_msg(
        message: *mut Message,
        options: i32,
        send_size: u32,
        receive_size: u32,
        receive_port: u32,
        timeout: u32,
        notify: u32,
    ) -> i32;
}

pub fn rotate(udid: &str, orientation: Orientation) -> Result<()> {
    guard("rotating", || {
        let device = simulator::device(udid)?;
        let event = send_event(&device, orientation);
        let control = Dtuhid::rotate(&device, orientation);
        match (event, control) {
            (Err(event), Err(control)) => Err(event.context(format!("{control:#}"))),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => {
                eprintln!("one of the ways to rotate is not available: {error:#}");
                Ok(())
            }
            (Ok(()), Ok(())) => Ok(()),
        }
    })?
}

/// Tells SpringBoard, which is enough unless the virtual machine controls the orientation.
fn send_event(device: &AnyObject, orientation: Orientation) -> Result<()> {
    // SAFETY: the selector and its types are the ones used for every other service, and the error
    // slot starts out null.
    let port = unsafe {
        let mut error: *mut AnyObject = ptr::null_mut();
        let port: u32 =
            msg_send![device, lookup: ns_string!("PurpleWorkspacePort"), error: &mut error];
        if port == 0 {
            return Err(describe(error, "the simulator does not accept rotations"));
        }
        port
    };
    let mut message = message(port, orientation);
    // SAFETY: the message is larger than the size it declares, and nothing is received.
    let result = unsafe {
        mach_msg(
            &mut message,
            MACH_SEND_MSG | MACH_SEND_TIMEOUT,
            MESSAGE_SIZE,
            0,
            0,
            TIMEOUT_MS,
            0,
        )
    };
    ensure!(result == 0, "could not send the rotation: {result:#x}");
    Ok(())
}

fn message(port: u32, orientation: Orientation) -> Message {
    let mut message = [0; 28];
    message[0] = COPY_SEND;
    message[1] = MESSAGE_SIZE;
    message[2] = port;
    message[5] = GS_EVENT;
    message[6] = ORIENTATION_CHANGED;
    // The size of the data that follows, and the data.
    message[18] = 4;
    // The same numbers as `UIDeviceOrientation`.
    message[19] = match orientation {
        Orientation::Portrait => 1,
        Orientation::UpsideDown => 2,
        Orientation::LandscapeLeft => 3,
        Orientation::LandscapeRight => 4,
    };
    message
}
