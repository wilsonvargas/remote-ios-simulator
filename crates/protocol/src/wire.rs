//! How the agent and a client talk over a byte stream, normally an SSH channel.
//!
//! The agent first writes [`MAGIC`], so that a client can skip anything the login shell printed.
//! After that, each message is a little-endian `u32` with the length of the rest, a tag byte and a
//! payload.

use std::io::{self, Error, ErrorKind, Read, Write};

use serde::{Deserialize, Serialize};

use crate::{Device, Orientation, Point, TouchPhase};

/// Changes whenever the messages stop being compatible. Its first byte appears only once, which
/// [`skip_to_magic`] relies on.
pub const MAGIC: &[u8] = b"RSIM-5\n";

/// How much a login shell may print before the agent starts.
const MAX_PREAMBLE: u64 = 64 * 1024;
const MAX_LENGTH: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum AgentMessage {
    /// The simulator being streamed. Always the first message, unless it is an error.
    Hello(Device),
    /// One H.264 picture in Annex B format. Key frames carry their parameter sets.
    Video(Vec<u8>),
    /// A PNG at native resolution.
    Screenshot(Vec<u8>),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientMessage {
    Touch {
        phase: TouchPhase,
        at: Point,
        /// The other finger, which has to be there from the beginning of the touch to its end.
        second: Option<Point>,
    },
    Rotate(Orientation),
    /// A key of a keyboard connected to the simulator.
    Key {
        /// Its number in the keyboard page of the USB HID usage tables.
        usage: u8,
        pressed: bool,
    },
    /// The text that the simulator pastes from now on.
    Clipboard(String),
    /// Press and release the home button.
    Home,
    Screenshot,
}

const HELLO: u8 = 1;
const VIDEO: u8 = 2;
const SCREENSHOT: u8 = 3;
const ERROR: u8 = 4;
const CLIENT: u8 = 16;

impl AgentMessage {
    pub fn write_to(&self, writer: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Hello(device) => write_frame(writer, HELLO, &serde_json::to_vec(device)?),
            Self::Video(data) => write_frame(writer, VIDEO, data),
            Self::Screenshot(png) => write_frame(writer, SCREENSHOT, png),
            Self::Error(text) => write_frame(writer, ERROR, text.as_bytes()),
        }
    }

    /// Returns `None` when the stream ends between messages.
    pub fn read_from(reader: &mut impl Read) -> io::Result<Option<Self>> {
        let Some((tag, payload)) = read_frame(reader)? else {
            return Ok(None);
        };
        Ok(Some(match tag {
            HELLO => Self::Hello(serde_json::from_slice(&payload)?),
            VIDEO => Self::Video(payload),
            SCREENSHOT => Self::Screenshot(payload),
            ERROR => Self::Error(String::from_utf8_lossy(&payload).into_owned()),
            _ => return Err(unknown_tag(tag)),
        }))
    }
}

impl ClientMessage {
    pub fn write_to(&self, writer: &mut impl Write) -> io::Result<()> {
        write_frame(writer, CLIENT, &serde_json::to_vec(self)?)
    }

    /// Returns `None` when the stream ends between messages.
    pub fn read_from(reader: &mut impl Read) -> io::Result<Option<Self>> {
        match read_frame(reader)? {
            Some((CLIENT, payload)) => Ok(Some(serde_json::from_slice(&payload)?)),
            Some((tag, _)) => Err(unknown_tag(tag)),
            None => Ok(None),
        }
    }
}

/// Discards everything up to and including [`MAGIC`].
pub fn skip_to_magic(reader: &mut impl Read) -> io::Result<()> {
    let mut matched = 0;
    let mut reader = reader.take(MAX_PREAMBLE);
    let mut byte = [0];
    while reader.read(&mut byte)? == 1 {
        let [byte] = byte;
        matched = if byte == MAGIC[matched] {
            matched + 1
        } else {
            usize::from(byte == MAGIC[0])
        };
        if matched == MAGIC.len() {
            return Ok(());
        }
    }
    Err(Error::new(
        ErrorKind::UnexpectedEof,
        "the agent did not start, or its version is not compatible",
    ))
}

fn write_frame(writer: &mut impl Write, tag: u8, payload: &[u8]) -> io::Result<()> {
    let length = payload.len() + 1;
    if length > MAX_LENGTH {
        return Err(Error::new(ErrorKind::InvalidInput, "message too long"));
    }
    writer.write_all(&(length as u32).to_le_bytes())?;
    writer.write_all(&[tag])?;
    writer.write_all(payload)?;
    writer.flush()
}

fn read_frame(reader: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0; 5];
    // Only an end before the first byte is a clean one.
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    reader.read_exact(&mut header[1..])?;
    let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    if !(1..=MAX_LENGTH).contains(&length) {
        return Err(Error::new(ErrorKind::InvalidData, "invalid message length"));
    }
    let mut payload = vec![0; length - 1];
    reader.read_exact(&mut payload)?;
    Ok(Some((header[4], payload)))
}

fn unknown_tag(tag: u8) -> Error {
    Error::new(ErrorKind::InvalidData, format!("unknown message tag {tag}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_a_round_trip() {
        let sent = [
            AgentMessage::Hello(Device {
                udid: "AAAA".into(),
                name: "iPhone".into(),
                runtime: "iOS 27.0".into(),
                booted: true,
            }),
            AgentMessage::Video(vec![0, 0, 0, 1, 0x65]),
            AgentMessage::Screenshot(vec![]),
            AgentMessage::Error("ñ".into()),
        ];
        let mut bytes = Vec::new();
        for message in &sent {
            message.write_to(&mut bytes).unwrap();
        }
        let mut reader = bytes.as_slice();
        for message in &sent {
            let read = AgentMessage::read_from(&mut reader).unwrap();
            assert_eq!(read.as_ref(), Some(message));
        }
        assert_eq!(AgentMessage::read_from(&mut reader).unwrap(), None);

        let touch = ClientMessage::Touch {
            phase: TouchPhase::Moved,
            at: Point::new(0.1, 1.0).unwrap(),
            second: Point::new(0.9, 0.0),
        };
        for message in [
            touch,
            ClientMessage::Clipboard("ñ \"🙂\"\n".into()),
            ClientMessage::Rotate(Orientation::LandscapeLeft),
        ] {
            let mut bytes = Vec::new();
            message.write_to(&mut bytes).unwrap();
            let read = ClientMessage::read_from(&mut bytes.as_slice()).unwrap();
            assert_eq!(read, Some(message));
        }
    }

    #[test]
    fn truncated_or_invalid_messages_are_errors() {
        let mut bytes = Vec::new();
        AgentMessage::Error("hello".into())
            .write_to(&mut bytes)
            .unwrap();
        for end in 1..bytes.len() {
            assert!(AgentMessage::read_from(&mut &bytes[..end]).is_err());
        }
        assert!(AgentMessage::read_from(&mut [0u8; 5].as_slice()).is_err());
        assert!(AgentMessage::read_from(&mut [0xffu8; 5].as_slice()).is_err());
        assert!(AgentMessage::read_from(&mut [1, 0, 0, 0, 99].as_slice()).is_err());
    }

    #[test]
    fn magic_is_found_after_shell_output() {
        let mut stream = b"Welcome! RSIM RSRSIM-5\nrest".as_slice();
        skip_to_magic(&mut stream).unwrap();
        assert_eq!(stream, b"rest");
        assert!(skip_to_magic(&mut b"command not found".as_slice()).is_err());
    }
}
