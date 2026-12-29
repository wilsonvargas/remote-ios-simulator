//! Keeps copies of the projects of other computers, and builds and opens them here.
//!
//! What a build leaves in a copy stays there, so the next one is faster.

use std::{
    collections::HashMap,
    env, fs,
    io::{self, BufRead, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use rsim_protocol::project::{Files, is_inside};

use crate::{apps, simctl};

/// It has no spaces, which the tools that build apps do not always support.
const FOLDER: &str = "Library/Caches/RemoteSimulator/projects";
/// Goes before the environment, because the files of the shell may print something too.
const MARK: &str = "rsim-environment:";
/// How long the files of the shell can take.
const SHELL_TIMEOUT: Duration = Duration::from_secs(20);

pub struct Project(PathBuf);

impl Project {
    pub fn new(name: &str) -> Result<Self> {
        let home = env::home_dir().context("this user has no home folder")?;
        Self::inside(&home.join(FOLDER), name)
    }

    fn inside(folder: &Path, name: &str) -> Result<Self> {
        let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        ensure!(
            !name.is_empty() && name.chars().all(valid),
            "that is not the name of a project"
        );
        Ok(Self(folder.join(name)))
    }

    fn source(&self) -> PathBuf {
        self.0.join("source")
    }

    fn list(&self) -> PathBuf {
        self.0.join("files.json")
    }

    /// The files that were received. The ones that a build created are not there.
    pub fn files(&self) -> Files {
        if !self.source().is_dir() {
            return Files::new();
        }
        let list = fs::read(self.list()).ok();
        list.and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default()
    }

    fn save(&self, files: &Files) -> Result<()> {
        // It takes its place once it is complete.
        let new = self.0.join("files.new");
        fs::write(&new, serde_json::to_vec(files)?)?;
        fs::rename(new, self.list()).context("could not save the list of files")
    }

    /// Leaves the copy with the files that `input` lists in its first line. After it comes an
    /// archive of `size` bytes with the ones that are new or changed.
    pub fn update(&self, input: &mut impl BufRead, size: u64) -> Result<()> {
        let mut list = String::new();
        input.read_line(&mut list)?;
        let files: Files = serde_json::from_str(&list).context("the list of files is not valid")?;
        if let Some(path) = files.keys().find(|path| !is_inside(path)) {
            bail!("{path} is outside of the project");
        }
        let source = self.source();
        fs::create_dir_all(&source).context("could not create the folder of the project")?;
        let archive = self.0.join("changes.tar.gz");
        let mut file = fs::File::create(&archive)?;
        let received = io::copy(&mut input.take(size), &mut file)?;
        ensure!(received == size, "the project did not arrive complete");
        drop(file);

        let old = self.files();
        // If it does not finish, the next time these files are sent again.
        let unsure = old.keys().chain(files.keys()).map(|path| {
            let same = old
                .get(path)
                .filter(|content| files.get(path) == Some(content));
            (path.clone(), same.cloned().unwrap_or_default())
        });
        self.save(&unsure.collect())?;
        for path in old.keys().filter(|path| !files.contains_key(*path)) {
            // The list may have been changed by hand.
            if is_inside(path) {
                remove(&source, path)?;
            }
        }
        if size > 0 {
            // Without `m` the files would have the dates of the other computer, and a build could
            // believe that they are older than what it made with the previous ones.
            let (archive, source) = (text(&archive)?, text(&source)?);
            simctl::run("tar", &["-xmf", archive, "-C", source])
                .context("could not save the project")?;
        }
        fs::remove_file(&archive)?;
        self.save(&files)
    }

    /// Runs a command in a folder of the project, as in a terminal of this Mac.
    ///
    /// It is stopped, with everything it started, when `input` ends.
    pub fn run(
        &self,
        folder: &str,
        command: &str,
        input: impl Read + Send + 'static,
    ) -> Result<ExitStatus> {
        let folder = self.folder(folder)?;
        let mut child = Command::new("/bin/sh");
        child
            .args(["-c", command])
            .current_dir(folder)
            .envs(environment())
            // Some tools end when they cannot read more, so it stays open.
            .stdin(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut child, 0);
        let mut child = child.spawn().context("could not run a shell")?;
        let group = format!("-{}", child.id());
        thread::spawn(move || {
            let mut input = input;
            let _ = io::copy(&mut input, &mut io::sink());
            for signal in ["-TERM", "-KILL"] {
                let _ = Command::new("/bin/kill")
                    .args([signal, "--", &group])
                    .stderr(Stdio::null())
                    .status();
                thread::sleep(Duration::from_secs(3));
            }
        });
        // `wait` would close the input first.
        let _input = child.stdin.take();
        child.wait().context("could not wait for the command")
    }

    /// Installs the app that a build left in `products` and opens it. Returns its name.
    pub fn open(&self, products: &str, udid: &str) -> Result<String> {
        let app = self.app(products)?;
        let name = apps::install(udid, &app)?;
        apps::launch(udid, &app)?;
        Ok(name)
    }

    /// `products` is an `.app`, or a folder that has only one.
    fn app(&self, products: &str) -> Result<PathBuf> {
        let products = products.replace("{arch}", arch());
        let folder = self.folder(&products)?;
        let is_app = |path: &Path| path.extension().is_some_and(|extension| extension == "app");
        if is_app(&folder) {
            return Ok(folder);
        }
        let mut found: Vec<_> = fs::read_dir(&folder)?
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| is_app(path))
            .collect();
        let app = found.pop();
        ensure!(
            found.is_empty(),
            "the build left several apps in {products}"
        );
        app.with_context(|| format!("the build left no app in {products}"))
    }

    fn folder(&self, folder: &str) -> Result<PathBuf> {
        let source = self.source();
        if folder.is_empty() {
            return Ok(source);
        }
        ensure!(is_inside(folder), "{folder} is outside of the project");
        let folder_path = source.join(folder);
        ensure!(folder_path.is_dir(), "there is no {folder} in the project");
        Ok(folder_path)
    }
}

/// Removes a file, and the folders that become empty.
fn remove(source: &Path, path: &str) -> Result<()> {
    let file = source.join(path);
    match fs::remove_file(&file) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied && file.is_dir() => {}
        Err(error)
            if !matches!(
                error.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
                    | io::ErrorKind::IsADirectory
            ) =>
        {
            return Err(error).with_context(|| format!("could not remove {path}"));
        }
        _ => {}
    }
    let folders = file.ancestors().skip(1);
    for folder in folders.take_while(|folder| *folder != source) {
        if fs::remove_dir(folder).is_err() {
            break;
        }
    }
    Ok(())
}

/// How .NET calls the processor of this Mac.
fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    }
}

/// The variables that a terminal would have. Over SSH, the files that add tools like `flutter` to
/// the `PATH` are not read.
fn environment() -> HashMap<String, String> {
    let mut variables = shell_environment().unwrap_or_else(|| env::vars().collect());
    // CocoaPods does not work without it.
    let is_utf8 = |name| {
        let value = variables
            .get(name)
            .map(|value: &String| value.to_uppercase());
        value.is_some_and(|value| value.contains("UTF-8"))
    };
    if !is_utf8("LANG") && !is_utf8("LC_ALL") {
        variables.insert("LANG".into(), "en_US.UTF-8".into());
        variables.remove("LC_ALL");
    }
    variables.insert("RSIM_ARCH".into(), arch().into());
    variables
}

fn shell_environment() -> Option<HashMap<String, String>> {
    let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let program = env::current_exe().ok()?;
    let program = program.to_str()?.replace('\'', r"'\''");
    let mut child = Command::new(shell)
        .args(["-ilc", &format!("'{program}' project environment")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = child.stdout.take()?;
    let (sender, answer) = mpsc::channel();
    thread::spawn(move || {
        let mut text = Vec::new();
        let _ = output.read_to_end(&mut text);
        let _ = sender.send(text);
    });
    let text = answer.recv_timeout(SHELL_TIMEOUT);
    if text.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    parse_environment(&String::from_utf8_lossy(&text.ok()?))
}

fn parse_environment(output: &str) -> Option<HashMap<String, String>> {
    let (_, json) = output.rsplit_once(MARK)?;
    serde_json::from_str(json.lines().next()?).ok()
}

/// What the shell runs to tell its variables.
pub fn print_environment() -> Result<()> {
    let variables = env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)));
    let variables: HashMap<_, _> = variables.collect();
    println!("\n{MARK}{}", serde_json::to_string(&variables)?);
    Ok(())
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().context("the path is not valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            // Tests run at the same time.
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let count = COUNT.fetch_add(1, Ordering::Relaxed);
            let name = format!("rsim-{name}-{}-{count}", std::process::id());
            let folder = env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn files(list: &[(&str, &str)]) -> Files {
        let list = list.iter();
        list.map(|(path, content)| ((*path).into(), (*content).into()))
            .collect()
    }

    /// What the client sends: the list and an archive with some files.
    fn send(project: &Project, all: &Files, changed: &[&str]) -> Result<()> {
        let staging = Folder::new("staging");
        for path in changed {
            let file = staging.0.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, &all[*path]).unwrap();
        }
        let mut input = serde_json::to_vec(all).unwrap();
        input.push(b'\n');
        let mut size = 0;
        if !changed.is_empty() {
            let archive = staging.0.join("changes");
            let mut arguments = vec!["-czf", "changes"];
            arguments.extend(changed);
            let made = Command::new("tar")
                .args(arguments)
                .current_dir(&staging.0)
                .status();
            assert!(made.unwrap().success());
            let archive = fs::read(archive).unwrap();
            size = archive.len() as u64;
            input.extend(archive);
        }
        project.update(&mut &input[..], size)
    }

    #[test]
    fn a_copy_follows_the_project_and_keeps_what_a_build_made() {
        let folder = Folder::new("project");
        let project = Project::inside(&folder.0, "app-1").unwrap();
        assert!(project.files().is_empty());

        let first = files(&[
            ("lib/main.dart", "1"),
            ("lib/old/gone.dart", "2"),
            ("a", "3"),
        ]);
        send(
            &project,
            &first,
            &["lib/main.dart", "lib/old/gone.dart", "a"],
        )
        .unwrap();
        assert_eq!(project.files(), first);
        let source = project.source();
        fs::create_dir_all(source.join("build")).unwrap();
        fs::write(source.join("build/made"), "here").unwrap();

        let second = files(&[("lib/main.dart", "4"), ("a", "3")]);
        send(&project, &second, &["lib/main.dart"]).unwrap();
        assert_eq!(project.files(), second);
        let read = |path: &str| fs::read_to_string(source.join(path)).unwrap();
        assert_eq!((read("lib/main.dart"), read("a")), ("4".into(), "3".into()));
        assert_eq!(read("build/made"), "here");
        assert!(!source.join("lib/old").exists());

        // Only removing files needs no archive.
        send(&project, &files(&[("a", "3")]), &[]).unwrap();
        assert!(!source.join("lib").exists());
    }

    #[test]
    fn an_update_that_fails_is_sent_again() {
        let folder = Folder::new("failed");
        let project = Project::inside(&folder.0, "app").unwrap();
        send(&project, &files(&[("a", "1"), ("b", "2")]), &["a", "b"]).unwrap();

        let mut input = serde_json::to_vec(&files(&[("a", "3"), ("b", "2")])).unwrap();
        input.extend(b"\nnot an archive");
        assert!(project.update(&mut &input[..], 14).is_err());
        assert_eq!(project.files(), files(&[("a", ""), ("b", "2")]));
        assert!(project.update(&mut &input[..], 15).is_err());

        let mut outside = serde_json::to_vec(&files(&[("../x", "1")])).unwrap();
        outside.push(b'\n');
        assert!(project.update(&mut &outside[..], 0).is_err());
        assert!(Project::inside(&folder.0, "../x").is_err());
    }

    #[test]
    fn finds_the_only_app_of_a_build() {
        let folder = Folder::new("products");
        let project = Project::inside(&folder.0, "app").unwrap();
        let products = project.source().join(format!("bin/ios-{}", arch()));
        fs::create_dir_all(products.join("One.app")).unwrap();
        fs::create_dir_all(products.join("One.app.dSYM")).unwrap();
        let app = products.join("One.app");
        assert_eq!(project.app("bin/ios-{arch}").unwrap(), app);
        assert_eq!(project.app("bin/ios-{arch}/One.app").unwrap(), app);
        assert!(project.app("bin").is_err());
        assert!(project.app("../..").is_err());
        fs::create_dir_all(products.join("Two.app")).unwrap();
        assert!(project.app("bin/ios-{arch}").is_err());
    }

    #[test]
    fn reads_the_environment_after_what_the_shell_prints() {
        let output = format!("Welcome!\n\n{MARK}{{\"PATH\":\"/a:/b\"}}\nbye\n");
        assert_eq!(parse_environment(&output).unwrap()["PATH"], "/a:/b");
        assert!(parse_environment("Welcome!\n").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn commands_run_in_the_project_and_can_be_stopped() {
        use std::time::Instant;

        let folder = Folder::new("commands");
        let project = Project::inside(&folder.0, "app").unwrap();
        send(&project, &files(&[("ios/a", "1")]), &["ios/a"]).unwrap();
        let (open, _keep) = io::pipe().unwrap();
        let command = "test -f a && test -n \"$RSIM_ARCH\" && exit 7";
        let status = project.run("ios", command, open).unwrap();
        assert_eq!(status.code(), Some(7));

        // The input has already ended.
        let start = Instant::now();
        let status = project
            .run("", "sleep 60 & sleep 60; wait", io::empty())
            .unwrap();
        assert!(!status.success() && start.elapsed() < Duration::from_secs(30));
    }
}
