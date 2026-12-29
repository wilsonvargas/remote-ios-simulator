//! An SSH server that answers like the agent.

// The example and the tests each use a part of it.
#![allow(dead_code)]

use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
    net::Ipv4Addr,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use openh264::{
    encoder::Encoder,
    formats::{RgbSliceU8, YUVBuffer},
};
use rsim_protocol::{
    Device, Orientation, Point, TouchPhase,
    project::Files,
    wire::{AgentMessage, ClientMessage, MAGIC},
};
use russh::{
    Channel, ChannelId, Disconnect, MethodKind, MethodSet,
    keys::{PrivateKey, ssh_key::private::Ed25519Keypair},
    server::{self, Auth, ChannelOpenHandle, Config, Handle, Msg, Session},
};
use tokio::net::TcpListener;

const WIDTH: usize = 402;
const HEIGHT: usize = 874;
const DEVICES: [(&str, &str); 5] = [
    ("iPhone 18 Pro", "iOS 27.0"),
    ("iPhone 18", "iOS 27.0"),
    ("iPad Air 13-inch (M4)", "iOS 27.0"),
    ("iPhone 16e", "iOS 26.2"),
    ("Apple Watch Series 12", "watchOS 13.0"),
];

/// An agent with this content does not work when it is installed.
pub const BROKEN: &[u8] = b"broken";

#[derive(Default)]
struct Mac {
    /// What `uname` prints, when it is not a Mac.
    system: Option<String>,
    disk_full: bool,
    /// The agents that were installed, by their path.
    agents: HashMap<String, Vec<u8>>,
    installs: usize,
    booted: HashSet<String>,
    home_presses: usize,
    /// The keys that went down or up.
    keys: Vec<(u8, bool)>,
    clipboard: String,
    orientation: Orientation,
    /// How many apps were installed.
    apps: usize,
    /// The files of the projects that were sent.
    projects: HashMap<String, Files>,
    /// What was done with the projects.
    project_log: Vec<String>,
    /// Whether the server of React Native is running.
    serving: bool,
    /// Commands with this text fail.
    failing: Option<String>,
    clients: Vec<Handle>,
}

type SharedMac = Arc<Mutex<Mac>>;

pub struct FakeMac {
    mac: SharedMac,
    port: u16,
    runtime: tokio::runtime::Handle,
    accepting: tokio::task::JoinHandle<()>,
}

impl FakeMac {
    /// Listens on this computer only. Each `identity` has a different host key.
    pub async fn start(port: u16, identity: u8) -> io::Result<Self> {
        let key = PrivateKey::from(Ed25519Keypair::from_seed(&[identity; 32]));
        let config = Arc::new(Config {
            keys: vec![key],
            methods: MethodSet::from(&[MethodKind::Password][..]),
            auth_rejection_time: Duration::from_millis(300),
            auth_rejection_time_initial: Some(Duration::ZERO),
            nodelay: true,
            ..Default::default()
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let port = listener.local_addr()?.port();
        let mac = SharedMac::default();
        let shared = Arc::clone(&mac);
        let accepting = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let client = Client {
                    mac: Arc::clone(&shared),
                    inputs: HashMap::new(),
                };
                tokio::spawn(server::run_stream(Arc::clone(&config), socket, client));
            }
        });
        Ok(Self {
            mac,
            port,
            runtime: tokio::runtime::Handle::current(),
            accepting,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Stops listening and drops every client.
    pub fn stop(&self) {
        self.accepting.abort();
        for client in std::mem::take(&mut self.mac.lock().unwrap().clients) {
            self.runtime.spawn(async move {
                let reason = Disconnect::ByApplication;
                let _ = client
                    .disconnect(reason, String::new(), String::new())
                    .await;
            });
        }
    }

    pub fn set_system(&self, name: &str) {
        self.mac.lock().unwrap().system = Some(name.to_owned());
    }

    pub fn fill_disk(&self) {
        self.mac.lock().unwrap().disk_full = true;
    }

    pub fn installed(&self, path: &str) -> Option<Vec<u8>> {
        self.mac.lock().unwrap().agents.get(path).cloned()
    }

    pub fn installs(&self) -> usize {
        self.mac.lock().unwrap().installs
    }

    pub fn is_booted(&self, udid: &str) -> bool {
        self.mac.lock().unwrap().booted.contains(udid)
    }

    pub fn set_booted(&self, udid: &str, booted: bool) {
        let mut mac = self.mac.lock().unwrap();
        if booted {
            mac.booted.insert(udid.to_owned());
        } else {
            mac.booted.remove(udid);
        }
    }

    pub fn keys(&self) -> Vec<(u8, bool)> {
        self.mac.lock().unwrap().keys.clone()
    }

    pub fn clipboard(&self) -> String {
        self.mac.lock().unwrap().clipboard.clone()
    }

    pub fn orientation(&self) -> Orientation {
        self.mac.lock().unwrap().orientation
    }

    pub fn apps(&self) -> usize {
        self.mac.lock().unwrap().apps
    }

    /// What was done with the projects since the last time.
    pub fn take_project_log(&self) -> Vec<String> {
        std::mem::take(&mut self.mac.lock().unwrap().project_log)
    }

    pub fn fail_commands_with(&self, text: Option<&str>) {
        self.mac.lock().unwrap().failing = text.map(str::to_owned);
    }

    pub fn home_presses(&self) -> usize {
        self.mac.lock().unwrap().home_presses
    }
}

impl Drop for FakeMac {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Client {
    mac: SharedMac,
    /// The standard input of each running command.
    inputs: HashMap<ChannelId, mpsc::Sender<Vec<u8>>>,
}

impl server::Handler for Client {
    type Error = anyhow::Error;

    async fn auth_password(&mut self, _: &str, password: &str) -> anyhow::Result<Auth> {
        Ok(if password == "mac" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn auth_succeeded(&mut self, session: &mut Session) -> anyhow::Result<()> {
        self.mac.lock().unwrap().clients.push(session.handle());
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> anyhow::Result<()> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> anyhow::Result<()> {
        let command = String::from_utf8_lossy(command).into_owned();
        println!("$ {command}");
        session.channel_success(channel)?;
        let (input, received) = mpsc::channel();
        self.inputs.insert(channel, input);
        let output = Output {
            handle: session.handle(),
            runtime: tokio::runtime::Handle::current(),
            channel,
        };
        let mac = Arc::clone(&self.mac);
        thread::spawn(move || {
            let status = run(&command, &mac, received, &output);
            output.finish(status);
        });
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        _: &mut Session,
    ) -> anyhow::Result<()> {
        if let Some(input) = self.inputs.get(&channel) {
            let _ = input.send(data.to_vec());
        }
        Ok(())
    }

    async fn channel_eof(&mut self, channel: ChannelId, _: &mut Session) -> anyhow::Result<()> {
        self.inputs.remove(&channel);
        Ok(())
    }

    async fn channel_close(&mut self, channel: ChannelId, _: &mut Session) -> anyhow::Result<()> {
        self.inputs.remove(&channel);
        Ok(())
    }
}

#[derive(Clone)]
struct Output {
    handle: Handle,
    runtime: tokio::runtime::Handle,
    channel: ChannelId,
}

impl Output {
    /// Returns whether the client is still there.
    fn write(&self, data: Vec<u8>) -> bool {
        self.runtime
            .block_on(self.handle.data(self.channel, data))
            .is_ok()
    }

    fn write_error(&self, data: Vec<u8>) {
        const STDERR: u32 = 1;
        let sent = self.handle.extended_data(self.channel, STDERR, data);
        let _ = self.runtime.block_on(sent);
    }

    fn send(&self, message: &AgentMessage) -> bool {
        let mut bytes = Vec::new();
        message.write_to(&mut bytes).unwrap();
        self.write(bytes)
    }

    fn finish(&self, status: u32) {
        self.runtime.block_on(async {
            let _ = self.handle.exit_status_request(self.channel, status).await;
            let _ = self.handle.eof(self.channel).await;
            let _ = self.handle.close(self.channel).await;
        });
    }
}

/// Does what the agent does with a command, and returns its exit status.
fn run(command: &str, mac: &SharedMac, input: mpsc::Receiver<Vec<u8>>, output: &Output) -> u32 {
    if let Some(script) = command.strip_prefix("/bin/sh -c ") {
        return run_script(script, mac, input, output);
    }
    let Some((agent, arguments)) = command.split_once("' ") else {
        return 127;
    };
    let agent = agent.trim_start_matches('\'');
    let installed = mac.lock().unwrap().agents.contains_key(agent);
    if !installed && !agent.ends_with("agent") {
        return 127;
    }
    if let Some(arguments) = arguments.strip_prefix("project ") {
        return run_project(arguments, mac, input, output);
    }
    let arguments: Vec<_> = arguments
        .split(' ')
        .map(|argument| argument.trim_matches('\''))
        .collect();
    match arguments[..] {
        ["list", "--json"] => {
            let json = serde_json::to_string(&devices(mac)).unwrap();
            output.write(format!("Text from a login shell\n{json}\n").into_bytes());
        }
        ["boot", udid] => {
            thread::sleep(Duration::from_millis(1500));
            mac.lock().unwrap().booted.insert(udid.to_owned());
        }
        ["shutdown", udid] => {
            thread::sleep(Duration::from_millis(1000));
            mac.lock().unwrap().booted.remove(udid);
        }
        ["install", "--udid", _, "--size", size] => {
            thread::sleep(Duration::from_millis(500));
            let received: usize = input.iter().map(|chunk| chunk.len()).sum();
            if received.to_string() != size {
                return 1;
            }
            mac.lock().unwrap().apps += 1;
            output.write(b"Text from a login shell\nFake\n".to_vec());
        }
        ["stream", "--udid", udid, "--max-height", _] => stream(udid, mac, input, output),
        _ => return 2,
    }
    0
}

/// Does what the agent does with projects, without building anything.
fn run_project(
    arguments: &str,
    mac: &SharedMac,
    input: mpsc::Receiver<Vec<u8>>,
    output: &Output,
) -> u32 {
    let mut parts = arguments.splitn(3, ' ');
    let mut next = || parts.next().unwrap_or_default();
    let (action, name, rest) = (next(), next(), next());
    let log = |text: String| mac.lock().unwrap().project_log.push(text);
    match action {
        "files" => {
            let files = mac.lock().unwrap().projects.get(name).cloned();
            let json = serde_json::to_string(&files.unwrap_or_default()).unwrap();
            output.write(format!("Text from a login shell\n{json}\n").into_bytes());
        }
        "update" => {
            let received: Vec<u8> = input.iter().flatten().collect();
            let end = received.iter().position(|byte| *byte == b'\n').unwrap();
            let (list, archive) = (&received[..end], &received[end + 1..]);
            assert_eq!(rest, format!("--size {}", archive.len()));
            let files: Files = serde_json::from_slice(list).unwrap();
            let mut sent = Vec::new();
            if !archive.is_empty() {
                let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
                for entry in archive.entries().unwrap() {
                    let path = entry.unwrap().path().unwrap().into_owned();
                    sent.push(path.to_str().unwrap().replace('\\', "/"));
                }
            }
            log(format!("update {}", sent.join(" ")));
            mac.lock().unwrap().projects.insert(name.into(), files);
        }
        "run" => {
            log(format!("run {rest}"));
            // The two bytes of a letter arrive apart.
            output.write(vec![0xc3]);
            output.write(vec![0xb1, b'\n']);
            let failing = mac.lock().unwrap().failing.clone();
            if failing.is_some_and(|text| rest.contains(&text)) {
                return 1;
            }
            if rest.contains("localhost:8081") {
                return u32::from(!mac.lock().unwrap().serving);
            }
            // These only end when they are told to.
            if rest.contains("flutter run") || rest.contains(" start --port") {
                let is_server = rest.contains(" start --port");
                mac.lock().unwrap().serving |= is_server;
                input.iter().for_each(drop);
                mac.lock().unwrap().serving &= !is_server;
                log("stopped".into());
                return 143;
            }
        }
        "open" => {
            log(format!("open {rest}"));
            output.write(b"Text from a login shell\nFake\n".to_vec());
        }
        _ => return 2,
    }
    0
}

/// Does what the scripts that check and install the agent do.
fn run_script(
    script: &str,
    mac: &SharedMac,
    input: mpsc::Receiver<Vec<u8>>,
    output: &Output,
) -> u32 {
    let (text, arguments) = script.rsplit_once("' sh '").unwrap();
    let arguments: Vec<_> = arguments.trim_end_matches('\'').split("' '").collect();
    match arguments[..] {
        [path] => {
            assert!(text.contains("--version"));
            let mac = mac.lock().unwrap();
            let mut answer = String::from("Text from a login shell\n");
            answer += mac.system.as_deref().unwrap_or("Darwin");
            if mac.agents.get(path).is_some_and(|agent| agent != BROKEN) {
                answer += concat!("\nrsim-agent ", env!("CARGO_PKG_VERSION"));
            }
            drop(mac);
            output.write((answer + "\n").into_bytes());
        }
        [path, size] => {
            if mac.lock().unwrap().disk_full {
                output.write_error(b"cat: stdout: No space left on device\n".to_vec());
                return 1;
            }
            let program: Vec<u8> = input.iter().flatten().collect();
            if program.len().to_string() != size {
                return 1;
            }
            let mut mac = mac.lock().unwrap();
            mac.agents.insert(path.to_owned(), program);
            mac.installs += 1;
        }
        _ => return 2,
    }
    0
}

fn devices(mac: &SharedMac) -> Vec<Device> {
    let booted = &mac.lock().unwrap().booted;
    DEVICES
        .iter()
        .enumerate()
        .map(|(index, (name, runtime))| {
            let udid = format!("FAKE-{index}");
            Device {
                name: (*name).into(),
                runtime: (*runtime).into(),
                booted: booted.contains(&udid),
                udid,
            }
        })
        .collect()
}

fn stream(udid: &str, mac: &SharedMac, input: mpsc::Receiver<Vec<u8>>, output: &Output) {
    output.write(b"Text from a login shell\n".to_vec());
    output.write(MAGIC.to_vec());
    let device = devices(mac).into_iter().find(|device| device.udid == udid);
    let Some(device) = device.filter(|device| device.booted) else {
        output.send(&AgentMessage::Error("the simulator is not booted".into()));
        return;
    };
    output.send(&AgentMessage::Hello(device));

    let screen = Arc::new(Mutex::new(Screen::default()));
    let (input_screen, input_mac) = (Arc::clone(&screen), Arc::clone(mac));
    let input_output = output.clone();
    let reading = thread::spawn(move || {
        read_input(input, &input_screen, &input_mac, &input_output);
    });

    let mut encoder = Encoder::new().unwrap();
    for step in 0.. {
        if reading.is_finished() {
            return;
        }
        let pixels = draw(step, &screen.lock().unwrap());
        let source = YUVBuffer::from_rgb_source(RgbSliceU8::new(&pixels, (WIDTH, HEIGHT)));
        let picture = encoder.encode(&source).unwrap().to_vec();
        if !picture.is_empty() && !output.send(&AgentMessage::Video(picture)) {
            return;
        }
        thread::sleep(Duration::from_millis(16));
    }
}

#[derive(Default)]
struct Screen {
    fingers: [Option<Point>; 2],
    /// Changes the color, to see the home button work.
    home_presses: usize,
}

struct Input {
    chunks: mpsc::Receiver<Vec<u8>>,
    current: io::Cursor<Vec<u8>>,
}

impl Read for Input {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let count = self.current.read(buffer)?;
            if count > 0 || buffer.is_empty() {
                return Ok(count);
            }
            match self.chunks.recv() {
                Ok(chunk) => self.current = io::Cursor::new(chunk),
                Err(_) => return Ok(0),
            }
        }
    }
}

fn read_input(
    chunks: mpsc::Receiver<Vec<u8>>,
    screen: &Mutex<Screen>,
    mac: &SharedMac,
    output: &Output,
) {
    let mut input = Input {
        chunks,
        current: io::Cursor::default(),
    };
    while let Ok(Some(message)) = ClientMessage::read_from(&mut input) {
        match &message {
            // It may be private.
            ClientMessage::Clipboard(text) => println!("Clipboard({} bytes)", text.len()),
            message => println!("{message:?}"),
        }
        match message {
            ClientMessage::Touch { phase, at, second } => {
                let down = phase != TouchPhase::Ended;
                screen.lock().unwrap().fingers = [Some(at), second].map(|at| at.filter(|_| down));
            }
            ClientMessage::Key { usage, pressed } => {
                mac.lock().unwrap().keys.push((usage, pressed));
            }
            ClientMessage::Rotate(to) => mac.lock().unwrap().orientation = to,
            ClientMessage::Clipboard(text) => mac.lock().unwrap().clipboard = text,
            ClientMessage::Home => {
                screen.lock().unwrap().home_presses += 1;
                mac.lock().unwrap().home_presses += 1;
            }
            ClientMessage::Screenshot => {
                output.send(&AgentMessage::Screenshot(b"Not a real picture".to_vec()));
            }
        }
    }
}

/// Red grows to the right and green downwards, with a blue line that moves down.
fn draw(step: usize, screen: &Screen) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(WIDTH * HEIGHT * 3);
    let line = step * 4 % HEIGHT;
    let blue = if screen.home_presses % 2 == 1 { 200 } else { 0 };
    let fingers = screen.fingers.map(|finger| {
        finger.map(|at| {
            (
                (at.x() * WIDTH as f64) as usize,
                (at.y() * HEIGHT as f64) as usize,
            )
        })
    });
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let touched = fingers
                .iter()
                .flatten()
                .any(|(fx, fy)| x.abs_diff(*fx) < 20 && y.abs_diff(*fy) < 20);
            pixels.extend(if touched {
                [255, 255, 255]
            } else if y.abs_diff(line) < 4 {
                [0, 0, 255]
            } else {
                [(x * 255 / WIDTH) as u8, (y * 255 / HEIGHT) as u8, blue]
            });
        }
    }
    pixels
}
