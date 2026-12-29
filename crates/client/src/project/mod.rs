//! `rsim run`: builds a project of this computer on the Mac, and opens it in a simulator.

mod files;
mod plan;

use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rsim_protocol::{Device, project::Files};
use tokio::{
    sync::oneshot,
    task::{JoinHandle, block_in_place},
    time::sleep,
};

use crate::{
    installer,
    remote::{Options, parse_devices},
    settings::Settings,
    ssh::{HostKeyQuestion, Login, Refused, Ssh, parse_address, quote},
};
use files::{Source, changed, copy_name};
use plan::{FLUTTER_RELOAD, Live, METRO_CHECK, Plan, Request};

/// Another program can give the password here, instead of someone who types it.
const PASSWORD: &str = "RSIM_PASSWORD";
/// How often to look for changes.
const TICK: Duration = Duration::from_millis(500);
/// The first time, the server has a lot to prepare.
const SERVER_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(clap::Args)]
pub struct Args {
    /// The folder of the project, or its .csproj
    #[arg(default_value = ".")]
    project: PathBuf,
    /// The Mac to use, as `user@host` or `user@host:port` [default: the last one]
    #[arg(long)]
    mac: Option<String>,
    /// The name or the identifier of the simulator [default: the one that is on]
    #[arg(long)]
    simulator: Option<String>,
    /// Keep running, and update the app whenever a file changes
    #[arg(long)]
    watch: bool,
    /// The folder to copy to the Mac [default: the repository or the solution of the project]
    #[arg(long)]
    root: Option<PathBuf>,
    /// The command that builds the project on the Mac, for the ones that are not recognized
    #[arg(long, requires = "app")]
    command: Option<String>,
    /// Where that command leaves the .app, or the folder with it, inside of the project
    #[arg(long, requires = "command")]
    app: Option<String>,
    /// More arguments for the tool that builds the project
    #[arg(last = true)]
    more: Vec<String>,
}

pub async fn run(args: Args, options: Options, settings: &mut Settings) -> Result<()> {
    let password = env::var(PASSWORD).unwrap_or_default();
    run_with(args, options, settings, password).await
}

async fn run_with(
    args: Args,
    options: Options,
    settings: &mut Settings,
    password: String,
) -> Result<()> {
    let found = plan::find(&Request {
        path: &args.project,
        root: args.root.as_deref(),
        custom: args.command.as_deref().zip(args.app.as_deref()),
        more: &args.more,
        watch: args.watch,
    })?;
    say(&format!(
        "{} project in {}",
        found.plan.kind,
        found.project().display()
    ));
    let (login, ssh) = connect(args.mac.as_deref(), password, &options, settings).await?;
    settings.remember(&login);
    let mut session = Session {
        ssh: Arc::new(ssh),
        agent: quote(&options.agent),
        name: copy_name(&found.root),
        source: Source::new(found.root, found.plan.ignored.clone()),
        sent: Files::new(),
        folder: found.folder,
        plan: found.plan,
        udid: String::new(),
    };
    session.udid = session.choose(args.simulator.as_deref()).await?;
    session.sent = session.received().await?;
    let result = if args.watch {
        session.watch().await
    } else {
        session.deploy().await
    };
    session.ssh.close().await;
    result
}

fn say(text: &str) {
    // Not every editor reads other characters well.
    println!("==> {text}");
}

async fn connect(
    mac: Option<&str>,
    password: String,
    options: &Options,
    settings: &Settings,
) -> Result<(Login, Ssh)> {
    let mut login = choose_mac(mac, settings)?;
    login.password = password;
    say(&format!("Connecting to {}", login.host));
    let known_hosts = || options.known_hosts.clone();
    let ssh = match Ssh::connect(&login, known_hosts(), Box::new(ask_trust)).await {
        Err(error) if login.password.is_empty() && needs_password(&error) => {
            ensure!(
                io::stdin().is_terminal(),
                "The Mac did not accept any SSH key from this computer, and there is nowhere to \
                 ask for the password. Set up an SSH key, or put the password in {PASSWORD}"
            );
            let question = format!("Password of {} on {}: ", login.user, login.host);
            login.password = block_in_place(|| rpassword::prompt_password(question))
                .context("could not ask for the password")?;
            Ssh::connect(&login, known_hosts(), Box::new(ask_trust)).await?
        }
        result => result?,
    };
    if let Some(bundled) = &options.bundled_agent {
        let installing = || say("Installing the agent on the Mac");
        installer::ensure(&ssh, &options.agent, bundled, installing).await?;
    }
    Ok((login, ssh))
}

fn needs_password(error: &anyhow::Error) -> bool {
    let refused = error.downcast_ref::<Refused>();
    refused.is_some_and(|refused| refused.needs_password)
}

/// The Mac that was asked for, with the user of the last time if it says none, or the last one.
fn choose_mac(mac: Option<&str>, settings: &Settings) -> Result<Login> {
    let login = |host: String, port, user: &str| Login {
        host,
        port,
        user: user.to_owned(),
        password: String::new(),
    };
    let Some(mac) = mac else {
        let last = settings.recent.first();
        let last = last.context("Say which Mac to use, with --mac user@host")?;
        return Ok(login(last.host.clone(), last.port, &last.user));
    };
    let (user, address) = match mac.rsplit_once('@') {
        Some((user, address)) => (Some(user.trim()), address),
        None => (None, mac),
    };
    let (host, port) =
        parse_address(address).with_context(|| format!("{mac} is not an address"))?;
    let known = settings.recent.iter();
    let mut known = known.filter(|recent| recent.host == host && recent.port == port);
    let user = user.or_else(|| known.next().map(|recent| recent.user.as_str()));
    let user = user.filter(|user| !user.is_empty());
    let user = user.with_context(|| format!("Say your user on the Mac, as in user@{host}"))?;
    Ok(login(host, port, user))
}

fn ask_trust(question: HostKeyQuestion) {
    println!(
        "This computer has not connected to this Mac before. Its identity is:\n  {}",
        question.fingerprint
    );
    let mut answer = String::new();
    if io::stdin().is_terminal() {
        print!("Is it your Mac? [y/N] ");
        let _ = io::stdout().flush();
        let _ = io::stdin().read_line(&mut answer);
    } else {
        println!("Open RemoteSimulator once to trust it.");
    }
    question.answer(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"));
}

struct Session {
    ssh: Arc<Ssh>,
    /// Quoted, to start a command.
    agent: String,
    /// The name of the copy of the project on the Mac.
    name: String,
    source: Source,
    /// The files that the copy has.
    sent: Files,
    folder: String,
    plan: Plan,
    udid: String,
}

/// A command that keeps running on the Mac.
struct Running {
    task: JoinHandle<Result<u32>>,
    stop: oneshot::Sender<()>,
}

impl Running {
    async fn stop(self) {
        // It may have ended.
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}

impl Session {
    async fn choose(&self, wanted: Option<&str>) -> Result<String> {
        let list = self.ssh.run(&format!("{} list --json", self.agent)).await?;
        let device = choose_simulator(parse_devices(&list)?, wanted)?;
        if device.booted {
            say(&format!("Using {} ({})", device.name, device.runtime));
        } else {
            say(&format!("Turning on {} ({})", device.name, device.runtime));
            let boot = format!("{} boot {}", self.agent, quote(&device.udid));
            self.ssh.run(&boot).await?;
            say("Open that simulator in RemoteSimulator to see it");
        }
        Ok(device.udid)
    }

    /// A command about the copy of the project.
    fn command(&self, action: &str) -> String {
        format!("{} project {action} {}", self.agent, self.name)
    }

    async fn received(&self) -> Result<Files> {
        let output = self.ssh.run(&self.command("files")).await?;
        // The login shell may print something before.
        let list = output.lines().rfind(|line| line.starts_with('{'));
        let list = list.context("the agent did not say what it has of the project")?;
        serde_json::from_str(list).context("the agent sent a list of files that is not valid")
    }

    /// Sends what changed since the last time, and returns those paths.
    async fn send(&mut self) -> Result<Vec<String>> {
        let files = block_in_place(|| self.source.files())?;
        if files == self.sent {
            return Ok(Vec::new());
        }
        let new = changed(&self.sent, &files);
        let archive = if new.is_empty() {
            Vec::new()
        } else {
            block_in_place(|| self.source.pack(new.iter().copied()))?
        };
        let gone = self.sent.keys().filter(|path| !files.contains_key(*path));
        let gone: Vec<_> = gone.cloned().collect();
        say(&format!(
            "Sending {} ({} KB)",
            count(new.len() + gone.len(), "changed file"),
            archive.len().div_ceil(1024)
        ));
        let command = format!("{} --size {}", self.command("update"), archive.len());
        let mut input = serde_json::to_vec(&files)?;
        input.push(b'\n');
        input.extend(archive);
        self.ssh.run_with_input(&command, input).await?;
        let changes = new.into_iter().cloned().chain(gone).collect();
        self.sent = files;
        Ok(changes)
    }

    /// Runs a command in the project, as in a terminal of the Mac.
    fn start(&self, command: &str) -> Running {
        let command = command.replace("{udid}", &self.udid);
        let command = format!(
            "{} {} --folder {}",
            self.command("run"),
            quote(&command),
            quote(&self.folder)
        );
        let ssh = Arc::clone(&self.ssh);
        let (stop, stopped) = oneshot::channel();
        Running {
            task: tokio::spawn(async move { ssh.attach(&command, stopped).await }),
            stop,
        }
    }

    async fn works(&self, command: &str) -> Result<bool> {
        let running = self.start(command);
        // Keeps `stop`, which would end the command.
        let status = running.task.await??;
        drop(running.stop);
        Ok(status == 0)
    }

    async fn build(&self) -> Result<()> {
        say("Building on the Mac");
        let start = Instant::now();
        ensure!(
            self.works(&self.plan.build).await?,
            "The project was not built. The reason is above"
        );
        say(&format!("Built in {} s", start.elapsed().as_secs()));
        Ok(())
    }

    async fn open(&self) -> Result<()> {
        let products = match &*self.folder {
            "" => self.plan.products.clone(),
            folder => format!("{folder}/{}", self.plan.products),
        };
        let command = format!(
            "{} {} --udid {}",
            self.command("open"),
            quote(&products),
            self.udid
        );
        let output = self.ssh.run(&command).await?;
        let name = output.lines().rfind(|line| !line.trim().is_empty());
        say(&format!("{} is open", name.unwrap_or("The app").trim()));
        Ok(())
    }

    /// Sends, builds and opens the project once.
    async fn deploy(&mut self) -> Result<()> {
        self.send().await?;
        self.build().await?;
        self.open().await
    }

    async fn watch(&mut self) -> Result<()> {
        match &self.plan.live {
            Some(Live::Flutter { run }) => {
                let run = run.clone();
                self.watch_flutter(&run).await
            }
            Some(Live::Metro { serve }) => {
                let serve = serve.clone();
                self.watch_metro(&serve).await
            }
            None => loop {
                if let Err(error) = self.deploy().await {
                    self.explain(error)?;
                }
                say("Waiting for changes. Press Ctrl+C to finish");
                self.wait_for_changes().await?;
            },
        }
    }

    /// Tells an error that can be solved by changing the project.
    fn explain(&self, error: anyhow::Error) -> Result<()> {
        if self.ssh.is_closed() {
            return Err(error);
        }
        eprintln!("{error:#}");
        Ok(())
    }

    /// Whether something changed, once it stopped changing.
    fn has_changes(&mut self, last: &mut Option<Files>) -> Result<bool> {
        ensure!(!self.ssh.is_closed(), "The connection was lost");
        let files = block_in_place(|| self.source.files())?;
        let is_new = files != self.sent;
        let is_quiet = last.as_ref() == Some(&files);
        *last = Some(files);
        Ok(is_new && is_quiet)
    }

    async fn wait_for_changes(&mut self) -> Result<()> {
        let mut last = None;
        while !self.has_changes(&mut last)? {
            sleep(TICK).await;
        }
        Ok(())
    }

    async fn watch_flutter(&mut self, run: &str) -> Result<()> {
        loop {
            self.send().await?;
            say("Building on the Mac. Then, every change will reload the app");
            let running = self.start(run);
            let (mut last, mut pending) = (None, false);
            let restart = loop {
                sleep(TICK).await;
                if running.task.is_finished() {
                    break false;
                }
                if self.has_changes(&mut last)? {
                    let changes = self.send().await?;
                    if changes.iter().any(|path| self.needs_build(path)) {
                        break true;
                    }
                    pending = true;
                }
                // Until the app is open it cannot reload, and it may have been built before.
                if pending {
                    pending = !self.works(FLUTTER_RELOAD).await?;
                }
            };
            running.stop().await;
            if !restart {
                say("Flutter ended. It will start again when something changes");
                self.wait_for_changes().await?;
            }
        }
    }

    async fn watch_metro(&mut self, serve: &str) -> Result<()> {
        loop {
            self.send().await?;
            if let Err(error) = self.build().await {
                self.explain(error)?;
                self.wait_for_changes().await?;
                continue;
            }
            ensure!(
                !self.works(METRO_CHECK).await?,
                "The Mac already has a server of React Native in the port 8081, which may be of \
                 another project. Close it and try again"
            );
            say("Starting the server of React Native");
            let server = self.start(serve);
            let start = Instant::now();
            while !server.task.is_finished() && !self.works(METRO_CHECK).await? {
                if start.elapsed() > SERVER_TIMEOUT {
                    server.stop().await;
                    bail!("The server of React Native did not start");
                }
                sleep(TICK).await;
            }
            ensure!(
                !server.task.is_finished(),
                "The server of React Native ended. The reason is above"
            );
            self.open().await?;
            say("Every change will reload the app. Press Ctrl+C to finish");
            let mut last = None;
            loop {
                sleep(TICK).await;
                ensure!(
                    !server.task.is_finished(),
                    "The server of React Native ended"
                );
                if self.has_changes(&mut last)? {
                    let changes = self.send().await?;
                    if changes.iter().any(|path| self.needs_build(path)) {
                        break;
                    }
                }
            }
            server.stop().await;
        }
    }

    /// Whether the app has to be built again to notice a change in this file.
    fn needs_build(&self, path: &str) -> bool {
        const FILES: [&str; 10] = [
            "pubspec.yaml",
            "pubspec.lock",
            "package.json",
            "package-lock.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "bun.lock",
            "app.json",
            "app.config.js",
            "app.config.ts",
        ];
        let inside = match &*self.folder {
            "" => Some(path),
            folder => path
                .strip_prefix(folder)
                .and_then(|path| path.strip_prefix('/')),
        };
        let name = path.rsplit('/').next().unwrap_or(path);
        FILES.contains(&name) || inside.is_some_and(|path| path.starts_with("ios/"))
    }
}

fn count(number: usize, name: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {name}{plural}")
}

/// The simulator that was asked for, the only one that is on, or the first iPhone.
/// The newest ones have to come first.
fn choose_simulator(devices: Vec<Device>, wanted: Option<&str>) -> Result<Device> {
    if let Some(wanted) = wanted {
        let is_wanted = |device: &Device| {
            device.udid.eq_ignore_ascii_case(wanted) || device.name.eq_ignore_ascii_case(wanted)
        };
        let mut found: Vec<_> = devices.into_iter().filter(is_wanted).collect();
        ensure!(
            !found.is_empty(),
            "The Mac has no simulator called {wanted}"
        );
        // There can be one for each version of iOS.
        let best = found.iter().position(|device| device.booted);
        return Ok(found.swap_remove(best.unwrap_or(0)));
    }
    let (mut on, off): (Vec<_>, Vec<_>) = devices.into_iter().partition(|device| device.booted);
    if on.len() > 1 {
        let names: Vec<_> = on.iter().map(|device| device.name.as_str()).collect();
        bail!(
            "Several simulators are on. Choose one with --simulator: {}",
            names.join(", ")
        );
    }
    let newest = || {
        off.into_iter()
            .find(|device| device.name.starts_with("iPhone"))
    };
    on.pop()
        .or_else(newest)
        .context("The Mac has no iPhone simulator. Add one in Xcode")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{remote::fake_mac::FakeMac, settings::Recent};
    use std::fs;

    #[test]
    fn chooses_the_simulator() {
        let device = |name: &str, runtime: &str, booted| Device {
            udid: format!("{name}-{runtime}"),
            name: name.into(),
            runtime: runtime.into(),
            booted,
        };
        let off = vec![
            device("iPad", "iOS 27.0", false),
            device("iPhone 18", "iOS 27.0", false),
            device("iPhone 17", "iOS 27.0", false),
            device("iPhone 17", "iOS 26.2", false),
        ];
        let choose = |devices: &[Device], wanted| {
            choose_simulator(devices.to_vec(), wanted).map(|device| device.udid)
        };
        assert_eq!(choose(&off, None).unwrap(), "iPhone 18-iOS 27.0");
        assert_eq!(choose(&off, Some("ipad")).unwrap(), "iPad-iOS 27.0");
        assert!(choose(&off, Some("iPhone 5")).is_err());
        assert_eq!(
            choose(&off, Some("iPhone 17")).unwrap(),
            "iPhone 17-iOS 27.0"
        );
        let mut on = off.clone();
        on[3].booted = true;
        assert_eq!(choose(&on, None).unwrap(), "iPhone 17-iOS 26.2");
        assert_eq!(
            choose(&on, Some("iPhone 17")).unwrap(),
            "iPhone 17-iOS 26.2"
        );
        on[0].booted = true;
        let error = choose(&on, None).unwrap_err().to_string();
        assert!(error.contains("iPad, iPhone 17"));
    }

    #[test]
    fn chooses_the_mac() {
        let mut settings = Settings::default();
        assert!(choose_mac(None, &settings).is_err());
        settings.recent = vec![Recent {
            host: "mac.local".into(),
            port: 22,
            user: "ana".into(),
        }];
        let choose = |mac| {
            let login = choose_mac(mac, &settings).ok()?;
            Some(format!("{}@{}:{}", login.user, login.host, login.port))
        };
        let last = Some("ana@mac.local:22".to_owned());
        assert_eq!(choose(None), last);
        assert_eq!(choose(Some("mac.local")), last);
        assert_eq!(choose(Some("eva@other:23")), Some("eva@other:23".into()));
        assert_eq!(choose(Some("other")), None);
        assert_eq!(choose(Some("@other")), None);
    }

    struct Test {
        mac: FakeMac,
        folder: PathBuf,
    }

    impl Test {
        /// A Mac that this computer already trusts, and a project.
        async fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let folder = env::temp_dir().join(format!("rsim-run-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            let mac = FakeMac::start(0, 1).await.unwrap();
            let test = Self { mac, folder };
            for (path, text) in files {
                test.write(path, text);
            }
            let login = Login {
                host: "127.0.0.1".into(),
                port: test.mac.port(),
                user: "ana".into(),
                password: "mac".into(),
            };
            let trust = |question: HostKeyQuestion| question.answer(true);
            let known_hosts = test.folder.join("known_hosts");
            let ssh = Ssh::connect(&login, known_hosts, Box::new(trust)).await;
            ssh.unwrap().close().await;
            test
        }

        fn write(&self, path: &str, text: &str) {
            let file = self.folder.join("app").join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn run(&self, watch: bool, password: &str) -> impl Future<Output = Result<()>> + use<> {
            let args = Args {
                project: self.folder.join("app"),
                mac: Some(format!("ana@127.0.0.1:{}", self.mac.port())),
                simulator: None,
                watch,
                root: None,
                command: None,
                app: None,
                more: Vec::new(),
            };
            let options = Options {
                agent: "rsim agent".into(),
                bundled_agent: None,
                max_height: 1600,
                screenshots: PathBuf::new(),
                known_hosts: self.folder.join("known_hosts"),
                video: None,
            };
            let password = password.to_owned();
            async move { run_with(args, options, &mut Settings::default(), password).await }
        }

        /// Waits until the last thing that happened starts like this, and returns all of it.
        async fn until(&self, last: &str) -> Vec<String> {
            let mut log = Vec::new();
            for _ in 0..1000 {
                log.extend(self.mac.take_project_log());
                if log.last().is_some_and(|text| text.starts_with(last)) {
                    return log;
                }
                sleep(Duration::from_millis(10)).await;
            }
            panic!("waited too long for {last}: {log:?}");
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    const DOTNET: &str =
        "<TargetFramework>net10.0-ios</TargetFramework><OutputType>Exe</OutputType>";

    #[tokio::test(flavor = "multi_thread")]
    async fn a_project_is_sent_built_and_opened() {
        let files = [("App.csproj", DOTNET), ("Main.cs", "1"), ("obj/x", "")];
        let test = Test::new("once", &files).await;
        test.run(false, "mac").await.unwrap();
        assert!(test.mac.is_booted("FAKE-0"));
        let build = "run 'dotnet build '\\''App.csproj'\\'' -c Debug -f net10.0-ios' --folder ''";
        let open = "open 'bin/Debug/net10.0-ios/iossimulator-{arch}' --udid FAKE-0";
        let log = test.mac.take_project_log();
        assert_eq!(log, ["update App.csproj Main.cs", build, open]);

        // Another run only sends what changed meanwhile.
        test.write("Main.cs", "22");
        test.run(false, "mac").await.unwrap();
        assert_eq!(test.mac.take_project_log(), ["update Main.cs", build, open]);

        test.mac.fail_commands_with(Some("dotnet"));
        let error = test.run(false, "mac").await.unwrap_err().to_string();
        assert!(error.contains("not built"));
        assert_eq!(test.mac.take_project_log(), [build]);

        let error = test.run(false, "wrong").await.unwrap_err().to_string();
        assert!(error.contains("password"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_project_is_built_again_when_it_changes() {
        let files = [("App.csproj", DOTNET), ("Main.cs", "1")];
        let test = Test::new("again", &files).await;
        test.mac.fail_commands_with(Some("dotnet"));
        let watching = tokio::spawn(test.run(true, "mac"));
        test.until("run").await;
        test.mac.fail_commands_with(None);
        test.write("Main.cs", "22");
        let log = test.until("open").await;
        assert_eq!((&*log[0], log.len()), ("update Main.cs", 3));
        fs::remove_file(test.folder.join("app/Main.cs")).unwrap();
        assert_eq!(test.until("open").await[0], "update ");
        test.mac.stop();
        let error = watching.await.unwrap().unwrap_err().to_string();
        assert!(error.contains("connection was lost"), "{error}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn flutter_reloads_and_starts_again_only_when_needed() {
        let files = [("pubspec.yaml", "flutter:\n"), ("lib/main.dart", "1")];
        let test = Test::new("flutter", &files).await;
        // The app is still opening.
        test.mac.fail_commands_with(Some("kill"));
        let watching = tokio::spawn(test.run(true, "mac"));
        let log = test.until("run").await;
        assert!(log[1].contains("-d FAKE-0"), "{log:?}");
        test.write("lib/main.dart", "22");
        assert_eq!(test.until("run").await[0], "update lib/main.dart");
        test.mac.fail_commands_with(None);
        assert!(test.until("run").await[0].contains("kill -USR1"));

        test.write("pubspec.yaml", "flutter:\n# more\n");
        let log = test.until("run 'mkdir").await;
        let after = log.iter().position(|text| text == "update pubspec.yaml");
        assert_eq!(log[after.unwrap() + 1], "stopped");
        watching.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn react_native_updates_itself() {
        let package = r#"{"dependencies":{"react-native":"1"}}"#;
        let files = [
            ("package.json", package),
            ("App.tsx", "1"),
            ("ios/Podfile", ""),
        ];
        let test = Test::new("native", &files).await;
        let watching = tokio::spawn(test.run(true, "mac"));
        let log = test.until("open").await;
        assert!(log[1].contains("xcodebuild"));
        assert!(log.iter().any(|text| text.contains("react-native start")));
        test.write("App.tsx", "22");
        assert_eq!(test.until("update").await, ["update App.tsx"]);
        test.write("ios/Podfile", "pod 'A'");
        let log = test.until("open").await;
        assert_eq!(log[..2], ["update ios/Podfile", "stopped"]);
        assert!(log[2].contains("xcodebuild"));

        // The first server is still running.
        let error = test.run(true, "mac").await.unwrap_err().to_string();
        assert!(error.contains("already has a server"));
        watching.abort();
    }
}
