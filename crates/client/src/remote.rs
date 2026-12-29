//! The connection to the Mac and its simulators, without anything about how they look.

use std::{
    cmp::Reverse,
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use eframe::egui::{self, ViewportId};
use rsim_protocol::{Device, wire::ClientMessage};
use serde::Serialize;
use tokio::{
    runtime::Handle,
    task::{JoinHandle, spawn_blocking},
    time::sleep,
};

use crate::{
    apps,
    discovery::{self, Host},
    installer,
    ssh::{HostKeyQuestion, Login, Refused, Ssh, quote},
    stream::{self, Notice, Stream, VideoSink},
};

/// How often the list is updated, as simulators can also change on the Mac.
const REFRESH: Duration = Duration::from_secs(10);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(5);
/// How long to wait for the simulators to turn off before disconnecting anyway.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);

pub struct Options {
    /// Where the agent is on the Mac.
    pub agent: String,
    /// The file to install there when it is missing. `None` if the user takes care of it.
    pub bundled_agent: Option<PathBuf>,
    pub max_height: u32,
    pub screenshots: PathBuf,
    pub known_hosts: PathBuf,
    /// Takes the video as it arrives, with the identifier of its simulator, instead of decoding it.
    pub video: Option<VideoSink>,
}

/// Whoever shows what happens, and has to know when to look again.
pub trait Watcher: Send + Sync {
    /// There is something new about everything, or only about a simulator.
    fn wake(&self, udid: Option<&str>);
    /// There will be something to do after this time.
    fn wake_after(&self, delay: Duration);
}

impl Watcher for egui::Context {
    fn wake(&self, udid: Option<&str>) {
        self.request_repaint_of(udid.map_or(ViewportId::ROOT, window_of));
    }

    fn wake_after(&self, delay: Duration) {
        self.request_repaint_after_for(delay, ViewportId::ROOT);
    }
}

pub enum Link {
    Offline {
        error: Option<String>,
    },
    Connecting {
        login: Login,
        question: Option<HostKeyQuestion>,
        /// Whether it is copying the agent to the Mac.
        installing: bool,
        /// Whether it is recovering a connection that was lost.
        again: bool,
    },
    Online {
        login: Login,
        ssh: Arc<Ssh>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Booting,
    ShuttingDown,
}

/// What the user wants to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Archive,
    /// In Windows and Linux an `.app` is a folder.
    Folder,
}

pub enum Phase {
    Booting,
    Streaming(Stream),
    /// It is not working, and why. The user can try again.
    Failed(String),
}

/// A simulator that is open in its own window.
pub struct Simulator {
    pub device: Device,
    pub phase: Phase,
    /// What has to be told once in its window.
    pub notice: Option<Notice>,
    /// The app that is being installed.
    pub installing: Option<String>,
}

/// The window of a simulator.
pub fn window_of(udid: &str) -> ViewportId {
    ViewportId::from_hash_of(udid)
}

#[derive(Default, Serialize)]
pub struct Scan {
    /// How many there have been, to tell them apart.
    pub count: u32,
    pub running: bool,
    pub hosts: Vec<Host>,
}

enum Event {
    Question(HostKeyQuestion),
    Installing,
    Connected(Result<Ssh>),
    Lost,
    Devices(Result<Vec<Device>>),
    Booted(String, Result<()>),
    ShutDown(String, Result<()>),
    Picked(String, PathBuf),
    Installed(String, Result<String>),
    Found(Host),
    ScanFinished,
}

/// Sends what background tasks find out to the main window.
#[derive(Clone)]
struct Courier {
    events: mpsc::Sender<(u32, Event)>,
    watcher: Arc<dyn Watcher>,
    /// The connection the task belongs to. What comes from an older one is ignored.
    connection: u32,
}

impl Courier {
    fn send(&self, event: Event) {
        let _ = self.events.send((self.connection, event));
        self.watcher.wake(None);
    }
}

pub struct Remote {
    runtime: Handle,
    options: Options,
    courier: Courier,
    events: mpsc::Receiver<(u32, Event)>,
    connecting: Option<JoinHandle<()>>,
    refreshed: Option<Instant>,
    /// When the list on its way was requested.
    refreshing: Option<Instant>,
    /// When a simulator was last turned on or off. A list requested before is out of date.
    changed: Option<Instant>,
    tasks: HashMap<String, Task>,
    /// The simulators to turn off once the connection recovers.
    pending: Vec<String>,
    /// Since when it waits for the simulators to turn off to disconnect.
    leaving: Option<Instant>,
    /// What has to be told once in the main window.
    notices: Vec<Notice>,
    pub link: Link,
    /// `None` until the Mac answers for the first time.
    pub devices: Option<Vec<Device>>,
    pub open: Vec<Simulator>,
    pub scan: Scan,
}

impl Remote {
    pub fn new(runtime: Handle, options: Options, watcher: Arc<dyn Watcher>) -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            runtime,
            options,
            courier: Courier {
                events: sender,
                watcher,
                connection: 0,
            },
            events,
            connecting: None,
            refreshed: None,
            refreshing: None,
            changed: None,
            tasks: HashMap::new(),
            pending: Vec::new(),
            leaving: None,
            notices: Vec::new(),
            link: Link::Offline { error: None },
            devices: None,
            open: Vec::new(),
            scan: Scan::default(),
        }
    }

    pub fn connect(&mut self, login: Login) {
        self.start_connecting(login, false);
    }

    /// Turns off the simulators that are open and then closes the connection.
    pub fn leave(&mut self) {
        while let Some(open) = self.open.last() {
            self.shut_down(open.device.udid.clone());
        }
        if self.is_shutting_down() {
            self.leaving = Some(Instant::now());
        } else {
            self.disconnect();
        }
    }

    /// Whether it waits for the simulators to turn off to disconnect.
    pub fn is_leaving(&self) -> bool {
        self.leaving.is_some()
    }

    /// Closes the connection right away, or stops trying to open it.
    pub fn disconnect(&mut self) {
        self.go_offline(None);
    }

    fn go_offline(&mut self, error: Option<String>) {
        if let Link::Online { ssh, .. } = &self.link {
            let ssh = Arc::clone(ssh);
            self.runtime.spawn(async move { ssh.close().await });
        }
        self.forget_tasks();
        self.link = Link::Offline { error };
        self.devices = None;
        self.open.clear();
        self.pending.clear();
        self.leaving = None;
    }

    /// Stops listening to everything that belongs to the current connection.
    fn forget_tasks(&mut self) {
        self.courier.connection += 1;
        if let Some(task) = self.connecting.take() {
            task.abort();
        }
        self.tasks.clear();
        for open in &mut self.open {
            if let Some(app) = open.installing.take() {
                let text = format!("The connection was lost before {app} was installed");
                open.notice = Some(Notice::Problem(text));
            }
        }
        self.refreshed = None;
        self.refreshing = None;
    }

    fn start_connecting(&mut self, login: Login, again: bool) {
        self.forget_tasks();
        let (target, courier) = (login.clone(), self.courier.clone());
        let known_hosts = self.options.known_hosts.clone();
        let agent = self.options.agent.clone();
        let bundled = self.options.bundled_agent.clone();
        self.connecting = Some(self.runtime.spawn(async move {
            let mut delay = Duration::from_millis(500);
            loop {
                let asker = courier.clone();
                let ask = Box::new(move |question| asker.send(Event::Question(question)));
                let result = async {
                    let ssh = Ssh::connect(&target, known_hosts.clone(), ask).await?;
                    if let Some(bundled) = &bundled {
                        let installing = || courier.send(Event::Installing);
                        installer::ensure(&ssh, &agent, bundled, installing).await?;
                    }
                    anyhow::Ok(ssh)
                }
                .await;
                match &result {
                    Err(error) if again && !error.is::<Refused>() => {}
                    _ => return courier.send(Event::Connected(result)),
                }
                sleep(delay).await;
                delay = (delay * 2).min(MAX_RETRY_DELAY);
            }
        }));
        self.link = Link::Connecting {
            login,
            question: None,
            installing: false,
            again,
        };
    }

    /// Says whether to trust the Mac that is waiting for it.
    pub fn answer(&mut self, trusted: bool) {
        if let Link::Connecting { question, .. } = &mut self.link
            && let Some(question) = question.take()
        {
            question.answer(trusted);
        }
    }

    pub fn start_scan(&mut self) {
        if self.scan.running {
            return;
        }
        self.scan = Scan {
            count: self.scan.count + 1,
            running: true,
            hosts: Vec::new(),
        };
        let courier = self.courier.clone();
        self.runtime.spawn(async move {
            discovery::scan(|host| courier.send(Event::Found(host))).await;
            courier.send(Event::ScanFinished);
        });
    }

    /// What is being done to a simulator.
    pub fn task(&self, udid: &str) -> Option<Task> {
        self.tasks.get(udid).copied()
    }

    pub fn is_shutting_down(&self) -> bool {
        self.tasks.values().any(|task| *task == Task::ShuttingDown)
    }

    pub fn simulator(&self, udid: &str) -> Option<&Simulator> {
        self.open.iter().find(|open| open.device.udid == udid)
    }

    fn simulator_mut(&mut self, udid: &str) -> Option<&mut Simulator> {
        self.open.iter_mut().find(|open| open.device.udid == udid)
    }

    /// Shows a simulator that is not open yet, after turning it on if needed.
    pub fn open(&mut self, device: Device) {
        let (on, udid) = (device.booted, device.udid.clone());
        self.open.push(Simulator {
            device,
            phase: Phase::Booting,
            notice: None,
            installing: None,
        });
        if on {
            self.stream(&udid);
        } else {
            self.start(Task::Booting, udid);
        }
    }

    /// Tries again to show an open simulator.
    pub fn retry(&mut self, udid: String) {
        if let Some(open) = self.simulator_mut(&udid) {
            open.phase = Phase::Booting;
            self.start(Task::Booting, udid);
        }
    }

    /// Stops showing a simulator, and leaves it on.
    pub fn close(&mut self, udid: &str) {
        self.open.retain(|open| open.device.udid != udid);
    }

    /// Starts the video of an open simulator again, for someone who missed how it began.
    pub fn restart(&mut self, udid: &str) {
        if let Some(Phase::Streaming(_)) = self.simulator(udid).map(|open| &open.phase) {
            self.stream(udid);
        }
    }

    fn stream(&mut self, udid: &str) {
        let Link::Online { ssh, .. } = &self.link else {
            return;
        };
        let options = stream::Options {
            agent: self.options.agent.clone(),
            udid: udid.to_owned(),
            max_height: self.options.max_height,
            screenshots: self.options.screenshots.clone(),
            video: self.options.video.clone(),
        };
        let (watcher, shown) = (Arc::clone(&self.courier.watcher), udid.to_owned());
        let wake = move || watcher.wake(Some(&shown));
        let stream = Stream::open(&self.runtime, Arc::clone(ssh), options, wake);
        if let Some(open) = self.simulator_mut(udid) {
            open.phase = Phase::Streaming(stream);
        }
    }

    /// Turns a simulator off, and closes its window if it has one.
    pub fn shut_down(&mut self, udid: String) {
        self.open.retain(|open| open.device.udid != udid);
        match self.link {
            Link::Online { .. } => self.start(Task::ShuttingDown, udid),
            Link::Connecting { again: true, .. } => self.pending.push(udid),
            _ => {}
        }
    }

    fn start(&mut self, task: Task, udid: String) {
        let Link::Online { ssh, .. } = &self.link else {
            return;
        };
        let (name, event): (_, fn(String, Result<()>) -> Event) = match task {
            Task::Booting => ("boot", Event::Booted),
            Task::ShuttingDown => ("shutdown", Event::ShutDown),
        };
        let command = format!("{} {name} {}", quote(&self.options.agent), quote(&udid));
        let (ssh, courier) = (Arc::clone(ssh), self.courier.clone());
        self.tasks.insert(udid.clone(), task);
        self.runtime.spawn(async move {
            let result = ssh.run(&command).await.map(drop);
            courier.send(event(udid, result));
        });
    }

    /// Asks for the app to install, without stopping the windows.
    pub fn pick(&self, udid: String, pick: Pick) {
        let courier = self.courier.clone();
        thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let picked = match pick {
                Pick::Archive => dialog
                    .add_filter("Apps for the simulator", &apps::ARCHIVES)
                    .pick_file(),
                Pick::Folder => dialog
                    .set_title("Choose a folder that ends in .app")
                    .pick_folder(),
            };
            if let Some(app) = picked {
                courier.send(Event::Picked(udid, app));
            }
        });
    }

    /// Copies an app to the Mac and installs it in an open simulator.
    pub fn install(&mut self, udid: &str, app: PathBuf) {
        let Link::Online { ssh, .. } = &self.link else {
            return;
        };
        let (ssh, courier) = (Arc::clone(ssh), self.courier.clone());
        let Some(open) = self.simulator_mut(udid) else {
            return;
        };
        if let Some(other) = &open.installing {
            let text = format!("Wait until {other} is installed");
            open.notice = Some(Notice::Problem(text));
            return;
        }
        open.installing = Some(apps::name(&app));
        let udid = udid.to_owned();
        let command = format!(
            "{} install --udid {} --size",
            quote(&self.options.agent),
            quote(&udid)
        );
        self.runtime.spawn(async move {
            let result = async {
                let archive = spawn_blocking(move || apps::read(&app)).await??;
                let command = format!("{command} {}", archive.len());
                let output = ssh.run_with_input(&command, archive).await?;
                // The login shell may print something before.
                let name = output.lines().rfind(|line| !line.trim().is_empty());
                Ok(name.unwrap_or("The app").trim().to_owned())
            }
            .await;
            courier.send(Event::Installed(udid, result));
        });
    }

    fn refresh(&mut self) {
        let Link::Online { ssh, .. } = &self.link else {
            return;
        };
        self.refreshing = Some(Instant::now());
        let command = format!("{} list --json", quote(&self.options.agent));
        let (ssh, courier) = (Arc::clone(ssh), self.courier.clone());
        self.runtime.spawn(async move {
            let result = ssh.run(&command).await;
            courier.send(Event::Devices(
                result.and_then(|output| parse_devices(&output)),
            ));
        });
    }

    /// Handles what happened since the last call. Any window can call it.
    pub fn update(&mut self) {
        let mut changed = false;
        while let Ok((connection, event)) = self.events.try_recv() {
            changed = true;
            match event {
                Event::Found(host) => {
                    self.scan.hosts.push(host);
                    self.scan
                        .hosts
                        .sort_by_key(|host| (!host.likely_mac, host.address));
                }
                Event::ScanFinished => self.scan.running = false,
                event if connection == self.courier.connection => self.handle(event),
                _ => {}
            }
        }
        self.check_streams();
        self.update_list();
        if let Some(since) = self.leaving
            && (!self.is_shutting_down() || since.elapsed() > SHUTDOWN_TIMEOUT)
        {
            self.disconnect();
            changed = true;
        }
        if changed {
            self.wake();
        }
    }

    /// What to tell once in the main window.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// What to tell once in the window of a simulator.
    pub fn take_notice_of(&mut self, udid: &str) -> Option<Notice> {
        self.simulator_mut(udid)?.notice.take()
    }

    /// Draws every window again.
    pub fn wake(&self) {
        self.courier.watcher.wake(None);
        for open in &self.open {
            self.courier.watcher.wake(Some(&open.device.udid));
        }
    }

    fn check_streams(&mut self) {
        for open in &mut self.open {
            let Phase::Streaming(stream) = &open.phase else {
                continue;
            };
            let (notice, closed) = {
                let mut state = stream.state();
                (state.notice.take(), state.closed)
            };
            if closed {
                // If the connection was lost it will recover, and until then this is what is known.
                open.phase = Phase::Failed(match notice {
                    Some(Notice::Problem(text)) => text,
                    _ => "The simulator stopped sending its screen".into(),
                });
            } else if notice.is_some() {
                open.notice = notice;
            }
        }
    }

    /// Keeps the list up to date.
    fn update_list(&mut self) {
        if self.refreshing.is_some() || !matches!(self.link, Link::Online { .. }) {
            return;
        }
        let age = self.refreshed.map(|time| time.elapsed());
        match age.and_then(|age| REFRESH.checked_sub(age)) {
            Some(left) => self.courier.watcher.wake_after(left),
            None => self.refresh(),
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Question(new) => {
                if let Link::Connecting { question, .. } = &mut self.link {
                    *question = Some(new);
                }
            }
            Event::Installing => {
                if let Link::Connecting { installing, .. } = &mut self.link {
                    *installing = true;
                }
            }
            Event::Connected(Ok(ssh)) => self.go_online(ssh),
            Event::Connected(Err(error)) => self.go_offline(Some(format!("{error:#}"))),
            Event::Lost if self.is_leaving() => self.disconnect(),
            Event::Lost => {
                // These commands may not have arrived.
                let tasks = self.tasks.iter();
                let lost = tasks.filter(|(_, task)| **task == Task::ShuttingDown);
                self.pending.extend(lost.map(|(udid, _)| udid.clone()));
                if let Link::Online { login, .. } = &self.link {
                    self.start_connecting(login.clone(), true);
                }
            }
            Event::Devices(result) => {
                if self.refreshing.take() < self.changed {
                    self.refreshed = None;
                    return;
                }
                self.refreshed = Some(Instant::now());
                match result {
                    Ok(devices) => {
                        self.check_open(&devices);
                        self.devices = Some(devices);
                    }
                    // Without a list there is nothing to do with this Mac.
                    Err(error) if self.devices.is_none() => {
                        self.go_offline(Some(format!("{error:#}")));
                    }
                    Err(error) => self.warn(&error),
                }
            }
            Event::Booted(udid, result) => {
                self.finish(Task::Booting, &udid);
                let Some(open) = self.simulator_mut(&udid) else {
                    return;
                };
                if !matches!(open.phase, Phase::Booting) {
                    return;
                }
                match result {
                    Ok(()) => self.stream(&udid),
                    Err(error) => open.phase = Phase::Failed(format!("{error:#}")),
                }
            }
            Event::ShutDown(udid, result) => {
                self.finish(Task::ShuttingDown, &udid);
                if let Err(error) = result {
                    self.warn(&error);
                }
            }
            Event::Picked(udid, app) => self.install(&udid, app),
            Event::Installed(udid, result) => {
                if let Some(open) = self.simulator_mut(&udid) {
                    open.installing = None;
                    open.notice = Some(match result {
                        Ok(name) => Notice::Installed(name),
                        Err(error) => Notice::Problem(format!("{error:#}")),
                    });
                }
            }
            Event::Found(_) | Event::ScanFinished => {}
        }
    }

    fn go_online(&mut self, ssh: Ssh) {
        let Link::Connecting { login, .. } = &self.link else {
            return;
        };
        let ssh = Arc::new(ssh);
        let (watched, courier) = (Arc::clone(&ssh), self.courier.clone());
        self.runtime.spawn(async move {
            while !watched.is_closed() {
                sleep(Duration::from_millis(500)).await;
            }
            courier.send(Event::Lost);
        });
        self.link = Link::Online {
            login: login.clone(),
            ssh,
        };
        // Continues where the last connection was lost.
        for udid in std::mem::take(&mut self.pending) {
            self.start(Task::ShuttingDown, udid);
        }
        let open = self.open.iter().map(|open| {
            let booting = matches!(open.phase, Phase::Booting);
            (open.device.udid.clone(), booting)
        });
        for (udid, booting) in open.collect::<Vec<_>>() {
            if booting {
                self.start(Task::Booting, udid);
            } else {
                self.stream(&udid);
            }
        }
    }

    fn finish(&mut self, task: Task, udid: &str) {
        // It may be turning off before it finished turning on.
        if self.task(udid) == Some(task) {
            self.tasks.remove(udid);
        }
        if let Some(device) = self
            .devices
            .iter_mut()
            .flatten()
            .find(|device| device.udid == udid)
        {
            device.booted = task == Task::Booting;
        }
        self.changed = Some(Instant::now());
        self.refreshed = None;
    }

    /// Notices when someone turns off an open simulator on the Mac.
    fn check_open(&mut self, devices: &[Device]) {
        for open in &mut self.open {
            let is_on = |device: &Device| device.booted && device.udid == open.device.udid;
            if matches!(open.phase, Phase::Streaming(_)) && !devices.iter().any(is_on) {
                open.phase = Phase::Failed("The simulator was turned off on the Mac".into());
            }
        }
    }

    fn warn(&mut self, error: &anyhow::Error) {
        self.notices.push(Notice::Problem(format!("{error:#}")));
    }

    pub fn send(&self, udid: &str, message: ClientMessage) {
        if let Some(Phase::Streaming(stream)) = self.simulator(udid).map(|open| &open.phase) {
            stream.send(message);
        }
    }
}

/// Reads the agent's list, and ignores what the login shell may print before it.
pub fn parse_devices(output: &str) -> Result<Vec<Device>> {
    let json = output
        .lines()
        .rfind(|line| line.starts_with('['))
        .unwrap_or(output);
    let mut devices: Vec<Device> =
        serde_json::from_str(json).context("the agent sent a list that is not valid")?;
    // The agent cannot control watches, televisions or headsets.
    devices.retain(|device| device.runtime.starts_with("iOS"));
    // The newest system first, and the devices of each one in the order Xcode gives them.
    devices.sort_by_key(|device| Reverse(version(&device.runtime)));
    Ok(devices)
}

/// `iOS 26.2` -> `[26, 2]`
fn version(runtime: &str) -> Vec<u32> {
    runtime
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect()
}

#[cfg(test)]
#[path = "../examples/fake_mac/server.rs"]
pub mod fake_mac;

#[cfg(test)]
mod tests {
    use super::{fake_mac::FakeMac, *};
    use rsim_protocol::Orientation;
    use std::fs;
    use tokio::runtime::Runtime;

    struct Test {
        remote: Remote,
        mac: FakeMac,
        folder: PathBuf,
        runtime: Runtime,
    }

    impl Test {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("rsim-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            let runtime = Runtime::new().unwrap();
            let mac = runtime.block_on(FakeMac::start(0, 1)).unwrap();
            let options = Options {
                agent: "rsim agent".into(),
                bundled_agent: None,
                max_height: 1600,
                screenshots: folder.join("shots"),
                known_hosts: folder.join("known_hosts"),
                video: None,
            };
            let window = Arc::new(egui::Context::default());
            let remote = Remote::new(runtime.handle().clone(), options, window);
            Self {
                remote,
                mac,
                folder,
                runtime,
            }
        }

        fn login(&self, password: &str) -> Login {
            Login {
                host: "127.0.0.1".into(),
                port: self.mac.port(),
                user: "ana".into(),
                password: password.into(),
            }
        }

        #[track_caller]
        fn until(&mut self, what: &str, done: impl Fn(&Remote) -> bool) {
            for _ in 0..1000 {
                self.remote.update();
                if done(&self.remote) {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("waited too long for {what}");
        }

        #[track_caller]
        fn until_notice(&mut self, udid: &str) -> Notice {
            for _ in 0..1000 {
                self.remote.update();
                if let Some(notice) = self.remote.take_notice_of(udid) {
                    return notice;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("waited too long for a notice");
        }

        #[track_caller]
        fn connect(&mut self) {
            self.remote.connect(self.login("mac"));
            self.until("the question", has_question);
            self.remote.answer(true);
            self.until("the list", |remote| remote.devices.is_some());
        }

        /// Makes the app install this program as the agent.
        fn bundle(&mut self, program: &[u8]) {
            let file = self.folder.join("bundled");
            fs::create_dir_all(&self.folder).unwrap();
            fs::write(&file, program).unwrap();
            self.remote.options.agent = installer::agent_path();
            self.remote.options.bundled_agent = Some(file);
        }

        #[track_caller]
        fn fail_to_connect(&mut self) -> String {
            self.remote.connect(self.login("mac"));
            self.until("the question", has_question);
            self.remote.answer(true);
            self.until("the error", |remote| error(remote).is_some());
            error(&self.remote).unwrap().to_owned()
        }

        #[track_caller]
        fn open(&mut self, index: usize) -> String {
            let device = self.remote.devices.as_ref().unwrap()[index].clone();
            let udid = device.udid.clone();
            self.remote.open(device);
            self.until("the picture", |remote| has_picture(remote, &udid));
            udid
        }

        /// Replaces the Mac with another one at the same address.
        fn replace_mac(&mut self, identity: u8) {
            let port = self.mac.port();
            self.mac.stop();
            // The old one takes a moment to free the port.
            for _ in 0..200 {
                match self.runtime.block_on(FakeMac::start(port, identity)) {
                    Ok(mac) => {
                        self.mac = mac;
                        return;
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
            panic!("the port is still in use");
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            self.remote.disconnect();
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    fn has_question(remote: &Remote) -> bool {
        matches!(
            remote.link,
            Link::Connecting {
                question: Some(_),
                ..
            }
        )
    }

    fn has_picture(remote: &Remote, udid: &str) -> bool {
        match &remote.simulator(udid).unwrap().phase {
            Phase::Streaming(stream) => stream.state().frame.is_some(),
            _ => false,
        }
    }

    fn error(remote: &Remote) -> Option<&str> {
        match &remote.link {
            Link::Offline { error } => error.as_deref(),
            _ => None,
        }
    }

    #[test]
    fn a_mac_is_trusted_only_once_and_only_while_it_is_the_same() {
        let mut test = Test::new("trust");
        test.remote.connect(test.login("mac"));
        test.until("the question", has_question);
        test.remote.answer(false);
        test.until("the refusal", |remote| error(remote).is_some());
        assert!(error(&test.remote).unwrap().contains("did not trust"));

        test.connect();
        test.remote.disconnect();
        test.remote.connect(test.login("mac"));
        test.until("the list", |remote| remote.devices.is_some());
        test.remote.disconnect();

        test.replace_mac(2);
        test.remote.connect(test.login("mac"));
        test.until("the refusal", |remote| error(remote).is_some());
        assert!(error(&test.remote).unwrap().contains("identity"));
    }

    #[test]
    fn a_wrong_password_is_explained() {
        let mut test = Test::new("password");
        test.remote.connect(test.login("wrong"));
        test.until("the question", has_question);
        test.remote.answer(true);
        test.until("the refusal", |remote| error(remote).is_some());
        assert!(error(&test.remote).unwrap().contains("password"));
    }

    #[test]
    fn a_missing_agent_is_explained() {
        let mut test = Test::new("agent");
        test.remote.options.agent = "nothing here".into();
        assert!(test.fail_to_connect().contains("not installed"));
    }

    #[test]
    fn the_agent_is_installed_only_when_it_is_missing() {
        let mut test = Test::new("install");
        // Larger than what the connection accepts at once.
        let program: Vec<u8> = (0..5_000_000_u32).map(|n| (n % 251) as u8).collect();
        test.bundle(&program);
        test.connect();
        let path = installer::agent_path();
        assert!(test.mac.installed(&path).unwrap() == program);
        let udid = test.open(0);
        test.remote.shut_down(udid);
        test.remote.disconnect();

        // It is not needed again, not even the file.
        fs::remove_file(test.folder.join("bundled")).unwrap();
        test.remote.connect(test.login("mac"));
        test.until("the list", |remote| remote.devices.is_some());
        assert_eq!(test.mac.installs(), 1);
    }

    #[test]
    fn an_agent_that_cannot_be_installed_is_explained() {
        let mut test = Test::new("no-bundle");
        test.bundle(b"");
        fs::remove_file(test.folder.join("bundled")).unwrap();
        assert!(test.fail_to_connect().contains("Download the app again"));

        let mut test = Test::new("broken");
        test.bundle(fake_mac::BROKEN);
        assert!(test.fail_to_connect().contains("does not work"));

        let mut test = Test::new("not-a-mac");
        test.bundle(b"agent");
        test.mac.set_system("Linux");
        assert!(test.fail_to_connect().contains("not a Mac"));
        assert_eq!(test.mac.installs(), 0);

        let mut test = Test::new("full");
        test.bundle(&[0; 5_000_000]);
        test.mac.fill_disk();
        assert!(test.fail_to_connect().contains("No space left"));
    }

    #[test]
    fn a_simulator_is_turned_on_used_and_turned_off() {
        let mut test = Test::new("simulator");
        test.connect();
        assert!(!test.remote.devices.as_ref().unwrap()[0].booted);
        let udid = test.open(0);
        assert!(test.mac.is_booted(&udid));

        let turned = Orientation::LandscapeLeft;
        test.remote.send(&udid, ClientMessage::Rotate(turned));
        test.remote.send(&udid, ClientMessage::Home);
        test.remote
            .send(&udid, ClientMessage::Clipboard("ñ".into()));
        for pressed in [true, false] {
            test.remote
                .send(&udid, ClientMessage::Key { usage: 4, pressed });
        }
        test.remote.send(&udid, ClientMessage::Screenshot);
        assert!(matches!(test.until_notice(&udid), Notice::Saved(path) if path.exists()));
        assert_eq!(test.mac.home_presses(), 1);
        assert_eq!(test.mac.orientation(), turned);
        assert_eq!(test.mac.clipboard(), "ñ");
        assert_eq!(test.mac.keys(), [(4, true), (4, false)]);

        test.remote.shut_down(udid.clone());
        assert!(test.remote.open.is_empty());
        assert!(test.remote.is_shutting_down());
        test.until("the shutdown", |remote| !remote.is_shutting_down());
        assert!(!test.mac.is_booted(&udid));
    }

    #[test]
    fn an_app_is_installed_from_a_folder() {
        let mut test = Test::new("app");
        test.connect();
        let udid = test.open(0);
        let app = test.folder.join("Mine.app");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("Info.plist"), "info").unwrap();

        test.remote.install(&udid, app.clone());
        assert_eq!(test.remote.open[0].installing.as_deref(), Some("Mine.app"));
        // One at a time.
        test.remote.install(&udid, app);
        assert!(matches!(test.until_notice(&udid), Notice::Problem(text) if text.contains("Wait")));
        assert_eq!(test.until_notice(&udid), Notice::Installed("Fake".into()));
        assert_eq!(test.remote.open[0].installing, None);
        assert_eq!(test.mac.apps(), 1);

        test.remote.install(&udid, test.folder.join("missing.zip"));
        assert!(matches!(test.until_notice(&udid), Notice::Problem(_)));
        assert_eq!(test.mac.apps(), 1);
    }

    #[test]
    fn a_lost_connection_is_recovered_with_the_same_simulator() {
        let mut test = Test::new("recover");
        test.connect();
        let udid = test.open(0);
        test.replace_mac(1);
        test.mac.set_booted(&udid, true);
        test.until("the loss", |remote| {
            matches!(remote.link, Link::Connecting { again: true, .. })
        });
        test.until("the connection", |remote| {
            matches!(remote.link, Link::Online { .. })
        });
        test.until("the picture", |remote| has_picture(remote, &udid));
    }

    #[test]
    fn several_simulators_are_open_at_once() {
        let mut test = Test::new("several");
        test.connect();
        let (first, second) = (test.open(0), test.open(1));
        assert!(test.mac.is_booted(&first) && test.mac.is_booted(&second));

        test.remote.send(&second, ClientMessage::Screenshot);
        test.until_notice(&second);
        assert!(test.remote.simulator(&first).unwrap().notice.is_none());

        test.remote.shut_down(first.clone());
        test.until("the shutdown", |remote| !remote.is_shutting_down());
        assert!(!test.mac.is_booted(&first) && test.mac.is_booted(&second));
        test.remote.refreshed = None;
        test.until("the list", |remote| remote.refreshed.is_some());
        let open = test.remote.simulator(&second).unwrap();
        assert!(matches!(open.phase, Phase::Streaming(_)));
    }

    #[test]
    fn leaving_turns_off_every_open_simulator_first() {
        let mut test = Test::new("leave");
        test.connect();
        let (first, second) = (test.open(0), test.open(1));
        test.mac.set_booted("other", true);
        test.remote.leave();
        assert!(test.remote.is_leaving() && test.remote.open.is_empty());
        test.until("the end", |remote| !remote.is_leaving());
        assert!(matches!(test.remote.link, Link::Offline { error: None }));
        assert!(!test.mac.is_booted(&first) && !test.mac.is_booted(&second));
        assert!(test.mac.is_booted("other"));
    }

    #[test]
    fn a_simulator_closed_without_connection_is_turned_off_later() {
        let mut test = Test::new("later");
        test.connect();
        let udid = test.open(0);
        test.replace_mac(1);
        test.mac.set_booted(&udid, true);
        test.until("the loss", |remote| {
            matches!(remote.link, Link::Connecting { again: true, .. })
        });
        test.remote.shut_down(udid.clone());
        test.until("the connection", |remote| {
            matches!(remote.link, Link::Online { .. })
        });
        test.until("the shutdown", |remote| !remote.is_shutting_down());
        assert!(!test.mac.is_booted(&udid));
    }

    #[test]
    fn a_simulator_turned_off_on_the_mac_can_be_turned_on_again() {
        let mut test = Test::new("outside");
        test.connect();
        let udid = test.open(0);
        test.mac.set_booted(&udid, false);
        test.remote.refreshed = None;
        test.until("the notice", |remote| {
            matches!(&remote.open[0].phase, Phase::Failed(text) if text.contains("turned off"))
        });
        test.remote.retry(udid.clone());
        test.until("the picture", |remote| has_picture(remote, &udid));
        assert!(test.mac.is_booted(&udid));
    }

    #[test]
    fn lists_only_what_the_agent_controls_starting_with_the_newest_system() {
        let device = |name: &str, runtime: &str| Device {
            udid: name.into(),
            name: name.into(),
            runtime: runtime.into(),
            booted: false,
        };
        let devices = [
            device("a", "iOS 9.3"),
            device("b", "watchOS 13.0"),
            device("c", "iOS 27.0"),
            device("d", "iOS 26.2"),
            device("e", "iOS 27.0"),
        ];
        let json = serde_json::to_string(&devices[..]).unwrap();
        let names: Vec<_> = parse_devices(&format!("Welcome!\n{json}\n"))
            .unwrap()
            .into_iter()
            .map(|device| device.name)
            .collect();
        assert_eq!(names, ["c", "e", "d", "a"]);
        assert!(parse_devices("nothing").is_err());
    }
}
