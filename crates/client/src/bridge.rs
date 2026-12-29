//! Lets another program, like the extension for Visual Studio Code, show the simulators.
//!
//! It reads a [`Command`] in JSON from each line of the standard input, and ends when there are no
//! more. What it writes is a series of messages, each with a little-endian `u32` with the length
//! of the rest, a tag byte and a payload:
//!
//! - [`STATE`]: a [`State`] in JSON, whenever something in it changes.
//! - [`NOTICE`]: a [`Told`] in JSON.
//! - [`VIDEO`]: a byte with the length of the identifier of the simulator, the identifier, and an
//!   H.264 picture in Annex B format.

use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::Duration,
};

use anyhow::Result;
use rsim_protocol::{Device, wire::ClientMessage};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

use crate::{
    remote::{Link, Options, Phase, Remote, Scan, Task, Watcher},
    ssh::{DEFAULT_PORT, Login},
    stream::Notice,
};

const STATE: u8 = 1;
const NOTICE: u8 = 2;
const VIDEO: u8 = 3;
/// How often to look for what is only noticed with time, like a list that is out of date.
const TICK: Duration = Duration::from_secs(1);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Command {
    Connect {
        host: String,
        #[serde(default = "default_port")]
        port: u16,
        user: String,
        /// When empty, the user's SSH keys are used.
        #[serde(default)]
        password: String,
    },
    /// Whether to trust the Mac that is waiting for it.
    Answer(bool),
    /// The simulators stay on.
    Disconnect,
    Open(String),
    /// The simulator stays on.
    Close(String),
    ShutDown(String),
    /// Try again after a failure.
    Retry(String),
    /// Start the video again, for a decoder that cannot continue.
    Restart(String),
    Install(String, PathBuf),
    /// Look for Macs on the network.
    Scan,
    Send(String, ClientMessage),
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

#[derive(Serialize)]
struct State<'a> {
    /// `offline`, `connecting` or `online`.
    link: &'static str,
    /// Why it is offline.
    error: Option<&'a str>,
    /// The identity of a Mac that waits for an answer.
    fingerprint: Option<&'a str>,
    /// Whether it is copying the agent to the Mac.
    installing_agent: bool,
    /// Whether it is recovering a connection that was lost.
    again: bool,
    /// `null` until the Mac answers for the first time.
    devices: Option<Vec<Listed<'a>>>,
    open: Vec<Open<'a>>,
    scan: &'a Scan,
}

#[derive(Serialize)]
struct Listed<'a> {
    #[serde(flatten)]
    device: &'a Device,
    /// `booting` or `shutting_down`.
    task: Option<&'static str>,
}

#[derive(Serialize)]
struct Open<'a> {
    udid: &'a str,
    /// `booting`, `streaming` or `failed`.
    phase: &'static str,
    error: Option<&'a str>,
    /// The app that is being installed.
    installing: Option<&'a str>,
}

/// Something to tell the user once.
#[derive(Serialize)]
struct Told<'a> {
    /// The simulator it is about, if it is only one.
    udid: Option<&'a str>,
    /// `saved`, `installed` or `problem`.
    kind: &'static str,
    /// A path, the name of an app or what happened.
    text: String,
}

enum Input {
    Line(String),
    Wake,
    End,
}

struct Waker(mpsc::Sender<Input>);

impl Watcher for Waker {
    fn wake(&self, _: Option<&str>) {
        let _ = self.0.send(Input::Wake);
    }

    // There is a tick for this.
    fn wake_after(&self, _: Duration) {}
}

type Output = Arc<Mutex<dyn Write + Send>>;

/// Serves the other program until it closes the input or stops reading the output.
pub fn run(
    runtime: Handle,
    options: Options,
    input: impl BufRead + Send + 'static,
    output: impl Write + Send + 'static,
) -> Result<()> {
    let output: Output = Arc::new(Mutex::new(output));
    let (sender, inputs) = mpsc::channel();

    let video = Arc::clone(&output);
    let options = Options {
        video: Some(Arc::new(move |udid: &str, data: &[u8]| {
            // If nobody reads, the main loop finds out too.
            let length = [udid.len() as u8];
            let _ = write(&video, VIDEO, &[&length, udid.as_bytes(), data]);
        })),
        ..options
    };
    let mut remote = Remote::new(runtime, options, Arc::new(Waker(sender.clone())));

    thread::spawn(move || {
        for line in input.lines().map_while(io::Result::ok) {
            if sender.send(Input::Line(line)).is_err() {
                return;
            }
        }
        let _ = sender.send(Input::End);
    });

    let mut told = String::new();
    loop {
        match inputs.recv_timeout(TICK) {
            Ok(Input::Line(line)) => match serde_json::from_str(&line) {
                Ok(command) => act(&mut remote, command),
                // Without the line, because it may have a password.
                Err(error) => {
                    let text = format!("The command is not valid: {error}");
                    tell(&output, None, Notice::Problem(text))?;
                }
            },
            Ok(Input::Wake) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(Input::End) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        remote.update();
        for notice in remote.take_notices() {
            tell(&output, None, notice)?;
        }
        let open = remote.open.iter().map(|open| open.device.udid.clone());
        for udid in open.collect::<Vec<_>>() {
            if let Some(notice) = remote.take_notice_of(&udid) {
                tell(&output, Some(&udid), notice)?;
            }
        }
        let state = serde_json::to_string(&state(&remote))?;
        if state != told {
            write(&output, STATE, &[state.as_bytes()])?;
            told = state;
        }
    }
    remote.disconnect();
    Ok(())
}

fn act(remote: &mut Remote, command: Command) {
    match command {
        Command::Connect {
            host,
            port,
            user,
            password,
        } => {
            remote.disconnect();
            remote.connect(Login {
                host,
                port,
                user,
                password,
            });
        }
        Command::Answer(trusted) => remote.answer(trusted),
        Command::Disconnect => remote.disconnect(),
        Command::Open(udid) => {
            let mut devices = remote.devices.iter().flatten();
            let device = devices.find(|device| device.udid == udid).cloned();
            if let Some(device) = device
                && remote.simulator(&udid).is_none()
            {
                remote.open(device);
            }
        }
        Command::Close(udid) => remote.close(&udid),
        Command::ShutDown(udid) => remote.shut_down(udid),
        Command::Retry(udid) => remote.retry(udid),
        Command::Restart(udid) => remote.restart(&udid),
        Command::Install(udid, app) => remote.install(&udid, app),
        Command::Scan => remote.start_scan(),
        Command::Send(udid, message) => remote.send(&udid, message),
    }
}

fn state(remote: &Remote) -> State<'_> {
    let mut state = State {
        link: "online",
        error: None,
        fingerprint: None,
        installing_agent: false,
        again: false,
        devices: None,
        open: Vec::new(),
        scan: &remote.scan,
    };
    match &remote.link {
        Link::Offline { error } => {
            state.link = "offline";
            state.error = error.as_deref();
        }
        Link::Connecting {
            question,
            installing,
            again,
            ..
        } => {
            state.link = "connecting";
            state.fingerprint = question.as_ref().map(|asked| asked.fingerprint.as_str());
            state.installing_agent = *installing;
            state.again = *again;
        }
        Link::Online { .. } => {}
    }
    state.devices = remote.devices.as_ref().map(|devices| {
        let listed = devices.iter().map(|device| Listed {
            device,
            task: remote.task(&device.udid).map(|task| match task {
                Task::Booting => "booting",
                Task::ShuttingDown => "shutting_down",
            }),
        });
        listed.collect()
    });
    let open = remote.open.iter().map(|open| {
        let (phase, error) = match &open.phase {
            Phase::Booting => ("booting", None),
            Phase::Streaming(_) => ("streaming", None),
            Phase::Failed(error) => ("failed", Some(error.as_str())),
        };
        Open {
            udid: &open.device.udid,
            phase,
            error,
            installing: open.installing.as_deref(),
        }
    });
    state.open = open.collect();
    state
}

fn tell(output: &Output, udid: Option<&str>, notice: Notice) -> Result<()> {
    let (kind, text) = match notice {
        Notice::Saved(path) => ("saved", path.display().to_string()),
        Notice::Installed(app) => ("installed", app),
        Notice::Problem(text) => ("problem", text),
    };
    let told = serde_json::to_vec(&Told { udid, kind, text })?;
    Ok(write(output, NOTICE, &[&told])?)
}

fn write(output: &Output, tag: u8, payload: &[&[u8]]) -> io::Result<()> {
    let length = 1 + payload.iter().map(|part| part.len()).sum::<usize>();
    let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
    output.write_all(&(length as u32).to_le_bytes())?;
    output.write_all(&[tag])?;
    for part in payload {
        output.write_all(part)?;
    }
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::fake_mac::FakeMac;
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{BufReader, PipeReader, Read},
    };

    fn read(output: &mut PipeReader) -> (u8, Vec<u8>) {
        let mut head = [0; 5];
        output.read_exact(&mut head).unwrap();
        let length = u32::from_le_bytes(head[..4].try_into().unwrap());
        let mut payload = vec![0; length as usize - 1];
        output.read_exact(&mut payload).unwrap();
        (head[4], payload)
    }

    #[track_caller]
    fn until_state(output: &mut PipeReader, done: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..1000 {
            let (tag, payload) = read(output);
            if tag == STATE {
                let state = serde_json::from_slice(&payload).unwrap();
                if done(&state) {
                    return state;
                }
            }
        }
        panic!("the state never came");
    }

    #[test]
    fn another_program_connects_and_gets_the_video() {
        let folder = std::env::temp_dir().join(format!("rsim-bridge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mac = runtime.block_on(FakeMac::start(0, 1)).unwrap();
        let options = Options {
            agent: "rsim-agent".into(),
            bundled_agent: None,
            max_height: 1600,
            screenshots: folder.join("shots"),
            known_hosts: folder.join("known_hosts"),
            video: None,
        };
        let (input, mut commands) = io::pipe().unwrap();
        let (mut output, written) = io::pipe().unwrap();
        let handle = runtime.handle().clone();
        let bridge = thread::spawn(move || run(handle, options, BufReader::new(input), written));
        let mut say = |command: Value| writeln!(commands, "{command}").unwrap();

        say(json!({"connect": {
            "host": "127.0.0.1", "port": mac.port(), "user": "ana", "password": "mac"
        }}));
        until_state(&mut output, |state| state["fingerprint"].is_string());
        say(json!({"answer": true}));
        let state = until_state(&mut output, |state| state["devices"].is_array());
        assert_eq!(state["link"], "online");
        let udid = state["devices"][0]["udid"].as_str().unwrap().to_owned();

        say(json!({"open": udid}));
        for restarted in [false, true] {
            if restarted {
                say(json!({"restart": udid}));
            }
            // The first picture of a video is the only one that has its parameters.
            let begins = |data: &[u8]| data.starts_with(&[0, 0, 0, 1, 0x67]);
            loop {
                let (tag, payload) = read(&mut output);
                if tag == VIDEO {
                    let (name, data) = payload[1..].split_at(payload[0].into());
                    assert_eq!(name, udid.as_bytes());
                    if begins(data) {
                        break;
                    }
                }
            }
        }

        say(json!({"send": [udid, {"key": {"usage": 4, "pressed": true}}]}));
        say(json!({"send": [udid, "home"]}));
        say(json!({"what": 1}));
        loop {
            let (tag, payload) = read(&mut output);
            if tag == NOTICE {
                let told: Value = serde_json::from_slice(&payload).unwrap();
                assert_eq!(told["kind"], "problem");
                break;
            }
        }
        // Closing does not wait for what is on its way.
        for _ in 0..1000 {
            if !mac.keys().is_empty() && mac.home_presses() > 0 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!((mac.keys(), mac.home_presses()), (vec![(4, true)], 1));
        say(json!({"close": udid}));
        let state = until_state(&mut output, |state| state["open"] == json!([]));
        assert_eq!(state["devices"][0]["booted"], true);

        drop(commands);
        while output.read(&mut [0; 4096]).unwrap() > 0 {}
        bridge.join().unwrap().unwrap();
        fs::remove_dir_all(folder).unwrap();
    }
}
