//! Streams one simulator: shows its screen and sends it input.

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use eframe::egui::ColorImage;
use openh264::{decoder::Decoder, formats::YUVSource};
use rsim_protocol::{
    Device,
    wire::{AgentMessage, ClientMessage, skip_to_magic},
};
use russh::ChannelMsg;
use tokio::{runtime::Handle, sync::mpsc, task::JoinHandle};

use crate::ssh::{self, Ssh, quote};

/// How many pieces of the stream wait for the decoder before the Mac is asked to slow down.
const BUFFERED: usize = 16;

/// Takes the video of a simulator, given by its identifier, one H.264 picture at a time.
pub type VideoSink = Arc<dyn Fn(&str, &[u8]) + Send + Sync>;

/// What the window shows.
#[derive(Default)]
pub struct State {
    pub device: Option<Device>,
    /// The newest picture, until the window takes it.
    pub frame: Option<ColorImage>,
    pub decode_time: Option<Duration>,
    pub notice: Option<Notice>,
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Saved(PathBuf),
    /// The name of an app.
    Installed(String),
    Problem(String),
}

struct Shared {
    state: Mutex<State>,
    /// Tells the window that there is something new.
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        (self.wake)();
    }
}

pub struct Options {
    pub agent: String,
    pub udid: String,
    pub max_height: u32,
    pub screenshots: PathBuf,
    /// Who takes the video instead of decoding it here.
    pub video: Option<VideoSink>,
}

pub struct Stream {
    shared: Arc<Shared>,
    outgoing: mpsc::UnboundedSender<ClientMessage>,
    reader: JoinHandle<()>,
}

impl Stream {
    pub fn open(
        runtime: &Handle,
        ssh: Arc<Ssh>,
        options: Options,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            wake: Box::new(wake),
        });
        let (outgoing, messages) = mpsc::unbounded_channel();
        let (chunks, incoming) = mpsc::channel(BUFFERED);
        let command = command(&options.agent, &options.udid, options.max_height);

        let failure = Arc::new(Mutex::new(None));
        let reported = Arc::clone(&failure);
        let reader = runtime.spawn(async move {
            if let Err(error) = transfer(&ssh, &command, messages, chunks).await {
                *reported.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
            }
        });

        // Decoding is too slow to share a thread with the connection.
        let decoder_shared = Arc::clone(&shared);
        thread::spawn(move || {
            let incoming = Incoming {
                chunks: incoming,
                current: io::Cursor::default(),
            };
            let result = receive(incoming, &decoder_shared, &options);
            // What the agent or the connection said is more useful than how the stream ended.
            let failure = failure
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            decoder_shared.update(|state| {
                state.closed = true;
                if let Some(error) = failure.or(result.err()) {
                    state.notice = Some(Notice::Problem(format!("{error:#}")));
                }
            });
        });
        Self {
            shared,
            outgoing,
            reader,
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.shared.lock()
    }

    pub fn send(&self, message: ClientMessage) {
        // It only fails once the stream is closed, which the window already shows.
        let _ = self.outgoing.send(message);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Dropping `outgoing` closes the agent's input, which makes it lift the finger and exit.
        self.reader.abort();
    }
}

/// Carries the messages of one stream in both directions until it ends.
async fn transfer(
    ssh: &Ssh,
    command: &str,
    mut messages: mpsc::UnboundedReceiver<ClientMessage>,
    chunks: mpsc::Sender<Vec<u8>>,
) -> Result<()> {
    let (mut read, write) = ssh.start(command).await?.split();
    tokio::spawn(async move {
        while let Some(message) = messages.recv().await {
            let mut bytes = Vec::new();
            if message.write_to(&mut bytes).is_err() || write.data_bytes(bytes).await.is_err() {
                return;
            }
        }
        let _ = write.eof().await;
        let _ = write.close().await;
    });

    let (mut errors, mut status) = (Vec::new(), None);
    while let Some(message) = read.wait().await {
        match message {
            ChannelMsg::Data { data } => {
                if chunks.send(data.to_vec()).await.is_err() {
                    break; // The decoder failed, and has already said why.
                }
            }
            ChannelMsg::ExtendedData { data, .. } if errors.len() < 4096 => {
                errors.extend_from_slice(&data);
            }
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            _ => {}
        }
    }
    match status {
        Some(status) if status != 0 => Err(ssh::failure(status, &String::from_utf8_lossy(&errors))),
        _ => Ok(()),
    }
}

/// Lets the decoder's thread read what the connection receives.
struct Incoming {
    chunks: mpsc::Receiver<Vec<u8>>,
    current: io::Cursor<Vec<u8>>,
}

impl Read for Incoming {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let count = self.current.read(buffer)?;
            if count > 0 || buffer.is_empty() {
                return Ok(count);
            }
            match self.chunks.blocking_recv() {
                Some(chunk) => self.current = io::Cursor::new(chunk),
                None => return Ok(0),
            }
        }
    }
}

/// Handles the agent's messages until it disconnects.
fn receive(mut stream: impl Read, shared: &Shared, options: &Options) -> Result<()> {
    skip_to_magic(&mut stream).context("could not start the agent")?;
    let mut decoder = Decoder::new().context("could not create the video decoder")?;
    let mut device_name = String::from("simulator");
    while let Some(message) = AgentMessage::read_from(&mut stream).context("connection lost")? {
        match message {
            AgentMessage::Hello(device) => {
                device_name.clone_from(&device.name);
                shared.update(|state| state.device = Some(device));
            }
            AgentMessage::Video(data) => {
                if let Some(video) = &options.video {
                    video(&options.udid, &data);
                    continue;
                }
                let start = Instant::now();
                if let Some(frame) = decode(&mut decoder, &data)? {
                    shared.update(|state| {
                        state.frame = Some(frame);
                        state.decode_time = Some(start.elapsed());
                    });
                }
            }
            AgentMessage::Screenshot(png) => {
                let notice = match save(&png, &options.screenshots, &device_name) {
                    Ok(path) => Notice::Saved(path),
                    Err(error) => Notice::Problem(format!("{error:#}")),
                };
                shared.update(|state| state.notice = Some(notice));
            }
            AgentMessage::Error(text) => {
                shared.update(|state| state.notice = Some(Notice::Problem(text)));
            }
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

fn command(agent: &str, udid: &str, max_height: u32) -> String {
    let (agent, udid) = (quote(agent), quote(udid));
    format!("{agent} stream --udid {udid} --max-height {max_height}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::{
        encoder::Encoder,
        formats::{RgbSliceU8, YUVBuffer},
    };

    fn options() -> Options {
        Options {
            agent: "agent".into(),
            udid: "A".into(),
            max_height: 900,
            screenshots: "unused".into(),
            video: None,
        }
    }

    fn shared() -> Shared {
        Shared {
            state: Mutex::default(),
            wake: Box::new(|| ()),
        }
    }

    #[test]
    fn the_command_is_safe_to_run_in_a_shell() {
        assert_eq!(
            command("it's", "A; rm -rf ~", 900),
            r"'it'\''s' stream --udid 'A; rm -rf ~' --max-height 900"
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

        let mut stream = b"Last login: today\nRSIM-5\n".to_vec();
        for message in [
            AgentMessage::Video(video),
            AgentMessage::Error("a problem".into()),
        ] {
            message.write_to(&mut stream).unwrap();
        }
        let shared = shared();
        receive(stream.as_slice(), &shared, &options()).unwrap();

        let state = shared.lock();
        assert_eq!(state.notice, Some(Notice::Problem("a problem".into())));
        let frame = state.frame.as_ref().unwrap();
        assert_eq!(frame.resolution(), [width, height]);
        let [r, g, b, _] = frame.pixels()[width * height / 2].to_array();
        for (actual, expected) in [(r, 220), (g, 30), (b, 40)] {
            assert!(actual.abs_diff(expected) < 12, "got {r} {g} {b}");
        }
    }

    #[test]
    fn explains_an_agent_that_did_not_start() {
        let error = receive(b"zsh: no such file".as_slice(), &shared(), &options()).unwrap_err();
        assert!(error.to_string().contains("could not start the agent"));
    }
}
