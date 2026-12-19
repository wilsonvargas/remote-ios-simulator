//! Stands in for `ssh` and the agent, to work on the window without a Mac:
//!
//! ```sh
//! cargo build --example fake_ssh
//! cargo run -p rsim -- fake --ssh target/debug/examples/fake_ssh
//! ```
//!
//! It streams a moving pattern, draws a square where the finger is and prints every message.

use std::{
    io::{self, Write},
    process,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use openh264::{
    encoder::Encoder,
    formats::{RgbSliceU8, YUVBuffer},
};
use rsim_protocol::{
    Device, Point, TouchPhase,
    wire::{AgentMessage, ClientMessage, MAGIC},
};

const WIDTH: usize = 402;
const HEIGHT: usize = 874;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut stdout = io::stdout();
    stdout.write_all(b"Text from a login shell\n")?;
    stdout.write_all(MAGIC)?;
    AgentMessage::Hello(Device {
        udid: "FAKE".into(),
        name: "Fake iPhone".into(),
        runtime: "iOS 0.0".into(),
        booted: true,
    })
    .write_to(&mut stdout)?;

    let finger = Arc::new(Mutex::new(None));
    let input_finger = Arc::clone(&finger);
    thread::spawn(move || read_input(&input_finger));

    let mut encoder = Encoder::new()?;
    for step in 0.. {
        let pixels = draw(step, *finger.lock().unwrap());
        let source = YUVBuffer::from_rgb_source(RgbSliceU8::new(&pixels, (WIDTH, HEIGHT)));
        let picture = encoder.encode(&source)?.to_vec();
        if !picture.is_empty() {
            AgentMessage::Video(picture).write_to(&mut stdout)?;
        }
        thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}

fn read_input(finger: &Mutex<Option<Point>>) {
    while let Ok(Some(message)) = ClientMessage::read_from(&mut io::stdin()) {
        eprintln!("{message:?}");
        let reply = match message {
            ClientMessage::Touch { phase, at } => {
                *finger.lock().unwrap() = (phase != TouchPhase::Ended).then_some(at);
                continue;
            }
            ClientMessage::Screenshot => AgentMessage::Error("There is no real screen".into()),
        };
        if reply.write_to(&mut io::stdout()).is_err() {
            break;
        }
    }
    process::exit(0);
}

/// Red grows to the right and green downwards, with a blue line that moves down.
fn draw(step: usize, finger: Option<Point>) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(WIDTH * HEIGHT * 3);
    let line = step * 4 % HEIGHT;
    let finger = finger.map(|at| {
        (
            (at.x() * WIDTH as f64) as usize,
            (at.y() * HEIGHT as f64) as usize,
        )
    });
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let touched = finger.is_some_and(|(fx, fy)| x.abs_diff(fx) < 20 && y.abs_diff(fy) < 20);
            pixels.extend(if touched {
                [255, 255, 255]
            } else if y.abs_diff(line) < 4 {
                [0, 0, 255]
            } else {
                [(x * 255 / WIDTH) as u8, (y * 255 / HEIGHT) as u8, 0]
            });
        }
    }
    pixels
}
