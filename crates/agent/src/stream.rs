//! Serves one client over standard input and output, normally through SSH.

use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Write},
    process,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use rsim_protocol::{
    TouchPhase,
    wire::{AgentMessage, ClientMessage, MAGIC},
};

use crate::{
    encoder::Encoder,
    screen::Screen,
    simctl, simulator,
    touch::{self, TouchEvent, Transport},
};

const FRAME: Duration = Duration::from_micros(16_667);
/// Once the screen has been still for this long it is sent again, which lets the encoder sharpen
/// what it compressed in a hurry.
const REFINE_AFTER: Duration = Duration::from_millis(150);

#[derive(Clone)]
struct Output(Arc<Mutex<io::Stdout>>);

impl Output {
    fn send(&self, message: &AgentMessage) -> io::Result<()> {
        let mut stdout = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        message.write_to(&mut *stdout)
    }

    /// Tells the client about a problem that does not stop the stream.
    fn warn(&self, error: &anyhow::Error) {
        // If the client is gone the video loop finds out too.
        let _ = self.send(&AgentMessage::Error(format!("{error:#}")));
    }
}

/// Runs until the client disconnects or the stream fails.
pub fn run(udid: Option<&str>, max_height: usize) -> Result<()> {
    let mut stdout = io::stdout();
    stdout.write_all(MAGIC)?;
    stdout.flush()?;
    let output = Output(Arc::new(Mutex::new(stdout)));
    let result = stream(udid, max_height, &output);
    if let Err(error) = &result {
        output.warn(error);
    }
    result
}

fn stream(udid: Option<&str>, max_height: usize, output: &Output) -> Result<()> {
    let device = simctl::find(udid)?;
    ensure!(device.booted, "{} is not booted", device.name);
    let udid = device.udid.clone();
    output.send(&AgentMessage::Hello(device))?;

    let screen = simulator::guard("finding the screen", || {
        Screen::attach(&*simulator::device(&udid)?)
    })??;
    let input_output = output.clone();
    thread::spawn(move || {
        serve_input(&udid, &input_output);
        // The client closed the connection, so there is nobody left to stream to.
        process::exit(0);
    });

    let mut encoder = None;
    let mut seen = 0;
    let mut latest = None;
    let mut refined = true;
    loop {
        let started;
        match screen.next(&mut seen, (!refined).then_some(REFINE_AFTER)) {
            Some(surface) => {
                started = Instant::now();
                latest = Some(surface);
                refined = false;
            }
            None => {
                started = Instant::now();
                refined = true;
            }
        }
        let Some(surface) = &latest else { continue };
        // Writing blocks while the network is busy. Meanwhile new frames replace each other instead
        // of piling up, so the client always gets the most recent one.
        if let Some(picture) = Encoder::encode(&mut encoder, surface, max_height)? {
            output.send(&AgentMessage::Video(picture))?;
        }
        thread::sleep(FRAME.saturating_sub(started.elapsed()));
    }
}

/// Handles the client's messages until it disconnects.
fn serve_input(udid: &str, output: &Output) {
    let mut input = Input {
        udid,
        transport: None,
        touch: None,
        keys: BTreeSet::new(),
    };
    // Connecting takes a while, so it is done before the first touch.
    if let Err(error) = input.connect() {
        output.warn(&error);
    }

    let mut stdin = io::stdin().lock();
    loop {
        match ClientMessage::read_from(&mut stdin) {
            Ok(Some(ClientMessage::Touch { phase, at, second })) => {
                if let Err(error) = input.send(TouchEvent { phase, at, second }) {
                    output.warn(&error);
                }
            }
            Ok(Some(ClientMessage::Key { usage, pressed })) => {
                if let Err(error) = input.send_key(usage, pressed) {
                    output.warn(&error);
                }
            }
            Ok(Some(ClientMessage::Rotate(orientation))) => {
                if let Err(error) = touch::rotate(udid, orientation) {
                    output.warn(&error);
                }
            }
            // The next key may paste it, so it has to be there before going on.
            Ok(Some(ClientMessage::Clipboard(text))) => {
                if let Err(error) = simctl::copy(udid, &text) {
                    output.warn(&error);
                }
            }
            Ok(Some(ClientMessage::Home)) => {
                if let Err(error) = input.press_home() {
                    output.warn(&error);
                }
            }
            Ok(Some(ClientMessage::Screenshot)) => {
                let (udid, output) = (udid.to_owned(), output.clone());
                thread::spawn(move || match screenshot(&udid) {
                    Ok(png) => drop(output.send(&AgentMessage::Screenshot(png))),
                    Err(error) => output.warn(&error),
                });
            }
            Ok(None) => break,
            Err(error) => {
                output.warn(&error.into());
                break;
            }
        }
    }
    input.release();
}

struct Input<'a> {
    udid: &'a str,
    transport: Option<Box<dyn Transport>>,
    /// The last event of the touch, until it ends.
    touch: Option<TouchEvent>,
    /// The keys that are down.
    keys: BTreeSet<u8>,
}

impl Input<'_> {
    fn connect(&mut self) -> Result<&mut dyn Transport> {
        let transport = match self.transport.take() {
            Some(transport) => transport,
            None => touch::connect(self.udid, None)?.transport,
        };
        Ok(self.transport.insert(transport).as_mut())
    }

    fn send(&mut self, event: TouchEvent) -> Result<()> {
        if event.phase != TouchPhase::Began && self.touch.is_none() {
            return Ok(()); // The rest of a gesture that failed, and was already reported.
        }
        self.touch = (event.phase != TouchPhase::Ended).then_some(event);
        let result = self.connect().and_then(|transport| transport.send(event));
        if result.is_err() {
            // The next touch starts over with a new connection.
            self.transport = None;
            self.touch = None;
        }
        result
    }

    fn send_key(&mut self, usage: u8, pressed: bool) -> Result<()> {
        if pressed {
            self.keys.insert(usage);
        } else {
            self.keys.remove(&usage);
        }
        let result = self
            .connect()
            .and_then(|transport| transport.send_key(usage, pressed));
        if result.is_err() {
            self.transport = None;
        }
        result
    }

    fn press_home(&mut self) -> Result<()> {
        let result = self.connect().and_then(|transport| transport.press_home());
        if result.is_err() {
            self.transport = None;
        }
        result
    }

    /// Releases the fingers and the keys that the client left down.
    fn release(&mut self) {
        if self.touch.is_none() && self.keys.is_empty() {
            return;
        }
        if let Some(touch) = self.touch {
            let phase = TouchPhase::Ended;
            let _ = self.send(TouchEvent { phase, ..touch });
        }
        for usage in std::mem::take(&mut self.keys) {
            let _ = self.send_key(usage, false);
        }
        if let Some(transport) = &mut self.transport {
            let _ = transport.flush();
        }
    }
}

fn screenshot(udid: &str) -> Result<Vec<u8>> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("rsim-{}-{count}.png", process::id()));
    let png = simctl::screenshot(udid, &path).and_then(|()| Ok(fs::read(&path)?));
    let _ = fs::remove_file(&path);
    png
}
