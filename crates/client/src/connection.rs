//! Runs the agent through SSH and keeps the latest state it reported.

use std::{
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use eframe::egui::{self, ColorImage};
use openh264::{decoder::Decoder, formats::YUVSource};
use rsim_protocol::{
    Device,
    wire::{AgentMessage, ClientMessage, skip_to_magic},
};

pub struct Options {
    pub host: String,
    pub udid: Option<String>,
    pub agent: String,
    pub max_height: u32,
    pub ssh: PathBuf,
    pub screenshots: PathBuf,
}

/// What the window shows.
#[derive(Default)]
pub struct State {
    pub device: Option<Device>,
    /// The newest picture, until the window takes it.
    pub frame: Option<ColorImage>,
    pub decode_time: Option<Duration>,
    pub notice: Option<String>,
    pub closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    window: OnceLock<egui::Context>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        if let Some(window) = self.window.get() {
            window.request_repaint();
        }
    }
}

pub struct Connection {
    shared: Arc<Shared>,
    outgoing: mpsc::Sender<ClientMessage>,
    ssh: Child,
}

impl Connection {
    pub fn open(options: Options) -> Result<Self> {
        let mut ssh = Command::new(&options.ssh)
            .args(["-T", "-o", "ServerAliveInterval=5"])
            .arg(&options.host)
            .arg(remote_command(
                &options.agent,
                options.max_height,
                options.udid.as_deref(),
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("could not run {}", options.ssh.display()))?;
        let mut stdin = ssh.stdin.take().context("ssh has no standard input")?;
        let stdout = ssh.stdout.take().context("ssh has no standard output")?;

        // Writing can block, so it has its own thread. It ends with the connection.
        let (outgoing, messages) = mpsc::channel::<ClientMessage>();
        thread::spawn(move || {
            for message in messages {
                if message.write_to(&mut stdin).is_err() {
                    break;
                }
            }
        });

        let shared = Arc::<Shared>::default();
        let reader_shared = Arc::clone(&shared);
        thread::spawn(move || {
            let result = receive(BufReader::new(stdout), &reader_shared, &options.screenshots);
            reader_shared.update(|state| {
                state.closed = true;
                if let Err(error) = result {
                    state.notice = Some(format!("{error:#}"));
                }
            });
        });
        Ok(Self {
            shared,
            outgoing,
            ssh,
        })
    }

    /// Sets the window to repaint when something changes.
    pub fn repaint_with(&self, window: egui::Context) {
        let _ = self.shared.window.set(window);
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.shared.lock()
    }

    pub fn send(&self, message: ClientMessage) {
        // It only fails once the connection is closed, which the window already shows.
        let _ = self.outgoing.send(message);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // The agent lifts the finger and exits when its input closes.
        let _ = self.ssh.kill();
        let _ = self.ssh.wait();
    }
}

/// Handles the agent's messages until it disconnects.
fn receive(mut stream: impl Read, shared: &Shared, screenshots: &Path) -> Result<()> {
    skip_to_magic(&mut stream).context("could not start the agent; see the terminal")?;
    let mut decoder = Decoder::new().context("could not create the video decoder")?;
    let mut device_name = String::from("simulator");
    while let Some(message) = AgentMessage::read_from(&mut stream).context("connection lost")? {
        match message {
            AgentMessage::Hello(device) => {
                device_name.clone_from(&device.name);
                shared.update(|state| state.device = Some(device));
            }
            AgentMessage::Video(data) => {
                let start = Instant::now();
                if let Some(frame) = decode(&mut decoder, &data)? {
                    shared.update(|state| {
                        state.frame = Some(frame);
                        state.decode_time = Some(start.elapsed());
                    });
                }
            }
            AgentMessage::Screenshot(png) => {
                let notice = match save(&png, screenshots, &device_name) {
                    Ok(path) => format!("Saved {}", path.display()),
                    Err(error) => format!("{error:#}"),
                };
                shared.update(|state| state.notice = Some(notice));
            }
            AgentMessage::Error(text) => shared.update(|state| state.notice = Some(text)),
        }
    }
    Ok(())
}

fn decode(decoder: &mut Decoder, data: &[u8]) -> Result<Option<ColorImage>> {
    let picture = decoder.decode(data).context("could not decode the video")?;
    Ok(picture.map(|picture| {
        let (width, height) = picture.dimensions();
        let mut pixels = vec![0; width * height * 4];
        picture.write_rgba8(&mut pixels);
        ColorImage::from_rgba_unmultiplied([width, height], &pixels)
    }))
}

fn save(png: &[u8], folder: &Path, device: &str) -> Result<PathBuf> {
    let time = chrono::Local::now().format("%Y-%m-%d %H.%M.%S%.3f");
    let path = folder.join(format!("{} {time}.png", file_name(device)));
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(&path, png))
        .with_context(|| format!("could not save {}", path.display()))?;
    Ok(path)
}

/// Replaces what some system does not allow in file names.
fn file_name(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect()
}

fn remote_command(agent: &str, max_height: u32, udid: Option<&str>) -> String {
    let mut command = format!("{} stream --max-height {max_height}", quote(agent));
    if let Some(udid) = udid {
        command += &format!(" --udid {}", quote(udid));
    }
    command
}

/// Quotes an argument for the shell on the Mac.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::{
        encoder::Encoder,
        formats::{RgbSliceU8, YUVBuffer},
    };

    #[test]
    fn remote_command_is_safe_to_run_in_a_shell() {
        assert_eq!(
            remote_command("bin/rsim-agent", 900, None),
            "'bin/rsim-agent' stream --max-height 900"
        );
        assert_eq!(
            remote_command("it's", 900, Some("A; rm -rf ~")),
            r"'it'\''s' stream --max-height 900 --udid 'A; rm -rf ~'"
        );
    }

    #[test]
    fn device_names_become_valid_file_names() {
        assert_eq!(file_name("iPhone: a/b\\c"), "iPhone- a-b-c");
    }

    #[test]
    fn receives_video_and_errors() {
        let (width, height) = (64, 128);
        let red: Vec<u8> = [220, 30, 40].repeat(width * height);
        let source = YUVBuffer::from_rgb_source(RgbSliceU8::new(&red, (width, height)));
        let video = Encoder::new().unwrap().encode(&source).unwrap().to_vec();

        let mut stream = b"Last login: today\nRSIM-1\n".to_vec();
        for message in [
            AgentMessage::Video(video),
            AgentMessage::Error("a problem".into()),
        ] {
            message.write_to(&mut stream).unwrap();
        }
        let shared = Shared::default();
        receive(stream.as_slice(), &shared, Path::new("unused")).unwrap();

        let state = shared.lock();
        assert_eq!(state.notice.as_deref(), Some("a problem"));
        let frame = state.frame.as_ref().unwrap();
        assert_eq!(frame.resolution(), [width, height]);
        let [r, g, b, _] = frame.pixels()[width * height / 2].to_array();
        for (actual, expected) in [(r, 220), (g, 30), (b, 40)] {
            assert!(actual.abs_diff(expected) < 12, "got {r} {g} {b}");
        }
    }

    #[test]
    fn explains_an_agent_that_did_not_start() {
        let error = receive(
            b"zsh: no such file".as_slice(),
            &Shared::default(),
            Path::new("unused"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("could not start the agent"));
    }
}
