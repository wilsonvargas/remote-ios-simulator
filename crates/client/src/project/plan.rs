//! Finds out what a project is made with, and how to build it on the Mac.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use ignore::WalkBuilder;
use serde_json::Value;

use crate::ssh::quote;

/// What no build needs.
const TOOLS: [&str; 8] = [
    ".git",
    ".hg",
    ".svn",
    ".vs",
    ".vscode",
    ".idea",
    ".DS_Store",
    ".gradle",
];
const DOTNET: [&str; 3] = ["bin", "obj", "TestResults"];
/// Some of these are files with the paths of this computer, which Flutter writes again.
const FLUTTER: [&str; 9] = [
    "build",
    ".dart_tool",
    "Pods",
    ".symlinks",
    "ephemeral",
    "Generated.xcconfig",
    "flutter_export_environment.sh",
    ".flutter-plugins",
    ".flutter-plugins-dependencies",
];
const REACT_NATIVE: [&str; 6] = [
    "node_modules",
    "build",
    "Pods",
    "DerivedData",
    ".expo",
    ".xcode.env.local",
];
/// Where the project of a solution can be.
const DEPTH: usize = 4;

/// How changes reach an app that is open, without building it again.
#[derive(Debug, PartialEq)]
pub enum Live {
    /// `flutter run` builds and opens the app, and reloads it when it is told to.
    Flutter { run: String },
    /// A server notices the changes and reloads the app.
    Metro { serve: String },
}

/// The commands run in the folder of the project. In them, `{udid}` is the simulator.
#[derive(Debug, PartialEq)]
pub struct Plan {
    /// What it is made with.
    pub kind: &'static str,
    pub build: String,
    /// Where the build leaves the app. `{arch}` is the processor of the Mac.
    pub products: String,
    pub live: Option<Live>,
    /// What not to send.
    pub ignored: Vec<&'static str>,
}

/// A project on this computer.
#[derive(Debug)]
pub struct Found {
    /// What is sent to the Mac.
    pub root: PathBuf,
    /// Where the project is in it, with `/`.
    pub folder: String,
    pub plan: Plan,
}

impl Found {
    pub fn project(&self) -> PathBuf {
        match &*self.folder {
            "" => self.root.clone(),
            folder => self.root.join(folder),
        }
    }
}

pub struct Request<'a> {
    pub path: &'a Path,
    pub root: Option<&'a Path>,
    /// The command to build it, and where that leaves the app.
    pub custom: Option<(&'a str, &'a str)>,
    /// Arguments for the tool that builds it.
    pub more: &'a [String],
    pub watch: bool,
}

pub fn find(request: &Request) -> Result<Found> {
    let path = absolute(request.path)?;
    let more: String = request
        .more
        .iter()
        .map(|argument| format!(" {}", quote(argument)))
        .collect();
    let folder = if path.is_file() {
        path.parent().unwrap_or(&path).to_owned()
    } else {
        path.clone()
    };
    let (folder, plan) = if let Some((build, products)) = request.custom {
        let plan = Plan {
            kind: "Custom",
            build: format!("{build}{more}"),
            products: products.replace('\\', "/").trim_matches('/').to_owned(),
            live: None,
            ignored: TOOLS.to_vec(),
        };
        (folder, plan)
    } else if let Some(plan) = flutter(&folder, &more) {
        (folder, plan)
    } else if let Some(plan) = react_native(&folder, &more, request.watch)? {
        (folder, plan)
    } else if let Some(project) = dotnet_project(&path, &folder)? {
        let plan = dotnet(&project, &more)?;
        (project.parent().unwrap_or(&folder).to_owned(), plan)
    } else {
        bail!(
            "{} has no Flutter, React Native or .NET project for iOS. For other projects, say how \
             to build them with --command and --app",
            folder.display()
        );
    };
    let root = match request.root {
        Some(root) => absolute(root)?,
        None => find_root(&folder),
    };
    let inside = folder
        .strip_prefix(&root)
        .with_context(|| format!("the project is not inside of {}", root.display()))?;
    let parts = inside.iter().map(|part| part.to_str());
    let parts: Option<Vec<_>> = parts.collect();
    let folder = parts.context("the path of the project is not valid Unicode")?;
    Ok(Found {
        folder: folder.join("/"),
        root,
        plan,
    })
}

/// Unlike `canonicalize`, it does not return paths that start with `\\?\` on Windows.
fn absolute(path: &Path) -> Result<PathBuf> {
    ensure!(path.exists(), "{} does not exist", path.display());
    let path = std::path::absolute(path)?;
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            part => clean.push(part),
        }
    }
    Ok(clean)
}

/// The repository or the solution of a project, because it may use other folders in it.
fn find_root(project: &Path) -> PathBuf {
    let home = dirs::home_dir();
    let folders = || {
        project
            .ancestors()
            .take_while(|folder| Some(*folder) != home.as_deref() && folder.parent().is_some())
    };
    let repository = folders().find(|folder| folder.join(".git").exists());
    let solution = || {
        folders().find(|folder| {
            files_of(folder)
                .iter()
                .any(|file| has_extension(file, &["sln", "slnx"]))
        })
    };
    repository.or_else(solution).unwrap_or(project).to_owned()
}

fn files_of(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries.map(|entry| entry.path()).collect();
    files.sort();
    files
}

fn has_extension(file: &Path, wanted: &[&str]) -> bool {
    let extension = file.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| wanted.contains(&extension))
}

fn ignoring(names: &[&'static str]) -> Vec<&'static str> {
    [&TOOLS[..], names].concat()
}

fn flutter(folder: &Path, more: &str) -> Option<Plan> {
    let pubspec = fs::read_to_string(folder.join("pubspec.yaml")).ok()?;
    let uses_flutter = pubspec.lines().any(|line| line.trim() == "flutter:");
    uses_flutter.then(|| Plan {
        kind: "Flutter",
        build: format!("flutter build ios --simulator --debug{more}"),
        products: "build/ios/iphonesimulator".into(),
        live: Some(Live::Flutter {
            run: format!(
                "mkdir -p build && rm -f {PID} && exec flutter run --debug -d {{udid}} \
                 --pid-file {PID}{more}"
            ),
        }),
        ignored: ignoring(&FLUTTER),
    })
}

/// Where Flutter writes its process, to be told to reload the app.
const PID: &str = "build/rsim.pid";
/// Fails if the app is not open yet.
pub const FLUTTER_RELOAD: &str = "test -s build/rsim.pid && kill -USR1 \"$(cat build/rsim.pid)\"";
/// Fails if the server is not ready yet.
pub const METRO_CHECK: &str = "curl -fs -m 2 http://localhost:8081/status | grep -q running";

fn react_native(folder: &Path, more: &str, watch: bool) -> Result<Option<Plan>> {
    let Ok(package) = fs::read_to_string(folder.join("package.json")) else {
        return Ok(None);
    };
    let package: Value = serde_json::from_str(package.trim_start_matches('\u{feff}'))
        .with_context(|| format!("could not read {}", folder.join("package.json").display()))?;
    let uses = |name: &str| package["dependencies"].get(name).is_some();
    if !uses("react-native") && !uses("expo") {
        return Ok(None);
    }
    let has = |file: &str| {
        // In a repository with several packages, it is at the top.
        let mut folders = folder.ancestors().take(DEPTH);
        folders.any(|folder| folder.join(file).exists())
    };
    let install = if has("yarn.lock") {
        "yarn install"
    } else if has("pnpm-lock.yaml") {
        "pnpm install"
    } else if has("bun.lock") || has("bun.lockb") {
        "bun install"
    } else {
        "npm install --no-audit --no-fund"
    };
    // Without a folder for iOS, Expo makes it from its settings.
    let prebuild = if uses("expo") && !folder.join("ios").exists() {
        "if [ -n \"$new\" ] || [ ! -d ios ] || ! settings | cmp -s - ios/.rsim; then
  CI=1 npx expo prebuild --platform ios --no-install
  settings > ios/.rsim
  new=1
fi"
    } else {
        ""
    };
    // The app only looks for the server in `Debug`. Alone, it has to include its code.
    let configuration = if watch { "Debug" } else { "Release" };
    let build = format!(
        "set -e
packages() {{ cat package.json package-lock.json yarn.lock pnpm-lock.yaml bun.lock 2>/dev/null || true; }}
settings() {{ cat app.json app.config.js app.config.ts 2>/dev/null || true; }}
new=
mkdir -p node_modules
if ! packages | cmp -s - node_modules/.rsim; then
  {install}
  new=1
fi
{prebuild}
cd ios
if [ -f Podfile ] && {{ [ -n \"$new\" ] || ! cmp -s Podfile Pods/.rsim; }}; then
  if command -v pod >/dev/null; then pod install; else bundle install && bundle exec pod install; fi
  cp Podfile Pods/.rsim
fi
cd ..
packages > node_modules/.rsim
cd ios
workspace=$(ls -d *.xcworkspace | head -n 1)
xcodebuild -quiet -workspace \"$workspace\" -scheme \"${{workspace%.xcworkspace}}\" \
-configuration {configuration} -destination id={{udid}} -derivedDataPath build/rsim{more} build"
    );
    let serve = if uses("expo") {
        "exec npx expo start --port 8081"
    } else {
        "exec npx react-native start --port 8081"
    };
    Ok(Some(Plan {
        kind: if uses("expo") { "Expo" } else { "React Native" },
        build,
        products: format!("ios/build/rsim/Build/Products/{configuration}-iphonesimulator"),
        live: Some(Live::Metro {
            serve: serve.into(),
        }),
        ignored: ignoring(&REACT_NATIVE),
    }))
}

/// The project for iOS in this path, or in the folders inside when it is a solution.
fn dotnet_project(path: &Path, folder: &Path) -> Result<Option<PathBuf>> {
    let is_project = |file: &Path| has_extension(file, &["csproj", "fsproj"]);
    if is_project(path) {
        return Ok(Some(path.to_owned()));
    }
    let mut here: Vec<_> = files_of(folder)
        .into_iter()
        .filter(|file| is_project(file))
        .collect();
    if here.is_empty() {
        let ignored = ignoring(&DOTNET);
        let walk = WalkBuilder::new(folder)
            .standard_filters(false)
            .max_depth(Some(DEPTH))
            .filter_entry(move |entry| {
                let name = entry.file_name();
                !ignored.iter().any(|ignored| name == *ignored) && name != "node_modules"
            })
            .build();
        here = walk
            .flatten()
            .map(|entry| entry.into_path())
            .filter(|file| is_project(file))
            .collect();
        here.sort();
    }
    // The libraries of a solution can also be for iOS, but they are not programs.
    let is_app = |file: &PathBuf| {
        fs::read_to_string(file).is_ok_and(|text| {
            let text = text.to_lowercase();
            ios_framework(&text).is_some()
                && (text.contains(">exe</outputtype>") || text.contains("<applicationid>"))
        })
    };
    here.retain(is_app);
    ensure!(
        here.len() < 2,
        "there are several apps for iOS. Choose one of them:\n{}",
        here.iter()
            .map(|file| format!("  {}", file.display()))
            .collect::<Vec<_>>()
            .join("\n")
    );
    Ok(here.pop())
}

fn dotnet(project: &Path, more: &str) -> Result<Plan> {
    let text = fs::read_to_string(project)
        .with_context(|| format!("could not read {}", project.display()))?;
    let framework = ios_framework(&text).with_context(|| {
        format!(
            "{} does not say its version of .NET for iOS, like net10.0-ios. Say how to build it \
             with --command and --app",
            project.display()
        )
    })?;
    let name = project.file_name().and_then(|name| name.to_str());
    let name = name.context("the name of the project is not valid Unicode")?;
    Ok(Plan {
        kind: ".NET",
        // By default it is for the simulator and for the processor of the Mac.
        build: format!("dotnet build {} -c Debug -f {framework}{more}", quote(name)),
        products: format!("bin/Debug/{framework}/iossimulator-{{arch}}"),
        live: None,
        ignored: ignoring(&DOTNET),
    })
}

/// Finds a target framework like `net10.0-ios` or `net10.0-ios26.0`.
fn ios_framework(project: &str) -> Option<&str> {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    project.split(|c| !is_part(c)).find(|word| {
        let version = word.strip_prefix("net").and_then(|rest| {
            let (version, platform) = rest.split_once("-ios")?;
            let is_version = |text: &str| text.chars().all(|c| c.is_ascii_digit() || c == '.');
            (is_version(version) && is_version(platform)).then_some(version)
        });
        version.is_some_and(|version| version.contains('.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAUI: &str = r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup>
        <TargetFrameworks>net10.0-android</TargetFrameworks>
        <TargetFrameworks Condition="true">$(TargetFrameworks);net10.0-ios;net10.0-maccatalyst</TargetFrameworks>
        <OutputType>Exe</OutputType></PropertyGroup></Project>"#;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let folder = std::env::temp_dir().join(format!("rsim-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            for (path, text) in files {
                let file = folder.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, text).unwrap();
            }
            Self(folder)
        }

        fn find(&self, path: &str, watch: bool) -> Result<Found> {
            find(&Request {
                path: &self.0.join(path),
                root: None,
                custom: None,
                more: &["--one two".into()],
                watch,
            })
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn finds_the_app_of_a_solution() {
        let library = MAUI.replace("<OutputType>Exe</OutputType>", "");
        let folder = Folder::new(
            "solution",
            &[
                ("App.slnx", ""),
                ("src/My App/My App.csproj", MAUI),
                ("src/Shared/Shared.csproj", &library),
                ("src/Api/Api.csproj", "<OutputType>Exe</OutputType> net10.0"),
                ("src/My App/obj/Copy.csproj", MAUI),
            ],
        );
        for path in ["", "src", "src/My App", "src/My App/My App.csproj"] {
            let found = folder.find(path, false).unwrap();
            assert_eq!(found.root, folder.0, "{path}");
            assert_eq!(found.folder, "src/My App");
            let build = "dotnet build 'My App.csproj' -c Debug -f net10.0-ios '--one two'";
            assert_eq!(found.plan.build, build);
            let products = "bin/Debug/net10.0-ios/iossimulator-{arch}";
            assert_eq!(found.plan.products, products);
            assert!(found.plan.ignored.contains(&"obj"));
        }
        assert!(folder.find("src/Shared", false).is_err());

        let other = folder.0.join("Other/Other.csproj");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(other, MAUI).unwrap();
        let error = folder.find("", false).unwrap_err().to_string();
        assert!(error.contains("My App.csproj") && error.contains("Other.csproj"));
    }

    #[test]
    fn finds_frameworks_for_ios() {
        assert_eq!(ios_framework(MAUI), Some("net10.0-ios"));
        let one = "<TargetFramework>net11.0-ios26.2</TargetFramework>";
        assert_eq!(ios_framework(one), Some("net11.0-ios26.2"));
        for other in ["net10.0", "net10.0-android", "$(Net)-ios", "internet-ios"] {
            assert_eq!(ios_framework(other), None, "{other}");
        }
    }

    #[test]
    fn finds_flutter() {
        let pubspec = "name: a\r\ndependencies:\r\n  flutter:\r\n    sdk: flutter\r\n";
        let folder = Folder::new(
            "flutter",
            &[
                ("repo/.git/HEAD", ""),
                ("repo/apps/a/pubspec.yaml", pubspec),
            ],
        );
        let found = folder.find("repo/apps/a", true).unwrap();
        assert_eq!(found.root, folder.0.join("repo"));
        assert_eq!((found.plan.kind, &*found.folder), ("Flutter", "apps/a"));
        let Some(Live::Flutter { run }) = found.plan.live else {
            panic!("it cannot reload");
        };
        assert!(run.contains("flutter run --debug -d {udid} --pid-file"));
        assert!(run.contains(PID) && FLUTTER_RELOAD.contains(PID));
        assert!(run.ends_with(" '--one two'"));
        let folder = Folder::new("dart", &[("pubspec.yaml", "name: a\n")]);
        assert!(folder.find("", true).is_err());
    }

    #[test]
    fn finds_react_native_and_expo() {
        let package = r#"{"dependencies":{"react-native":"1"}}"#;
        let folder = Folder::new(
            "native",
            &[
                ("package.json", package),
                ("yarn.lock", ""),
                ("ios/Podfile", ""),
            ],
        );
        let plan = folder.find("", false).unwrap().plan;
        assert!(plan.products.ends_with("Release-iphonesimulator"));
        assert!(plan.build.contains("yarn install") && !plan.build.contains("expo prebuild"));
        let plan = folder.find("", true).unwrap().plan;
        assert!(plan.products.ends_with("Debug-iphonesimulator"));

        let expo = r#"{"dependencies":{"expo":"1","react-native":"1"}}"#;
        let folder = Folder::new("expo", &[("package.json", expo)]);
        let plan = folder.find("", true).unwrap().plan;
        assert_eq!(plan.kind, "Expo");
        assert!(plan.build.contains("npm install") && plan.build.contains("expo prebuild"));

        let folder = Folder::new("web", &[("package.json", r#"{"name":"web"}"#)]);
        assert!(folder.find("", true).is_err());
    }

    /// Runs the real script, with tools that only write what they are asked.
    #[cfg(unix)]
    #[test]
    fn react_native_installs_only_when_something_changed() {
        use std::process::Command;

        let package = r#"{"dependencies":{"expo":"1"}}"#;
        let folder = Folder::new("script", &[("package.json", package), ("app.json", "{}")]);
        let plan = folder.find("", true).unwrap().plan;
        let tools = "log() { echo \"$1 $2\" >> log; }
            npm() { echo npm >> log; }
            npx() { echo prebuild >> log; mkdir -p ios/App.xcworkspace; echo 1 > ios/Podfile; }
            pod() { echo pod >> ../log; mkdir -p Pods; }
            xcodebuild() { echo \"$5 $9\" >> ../log; }\n";
        let mut run = |expected: &[&str]| {
            let log = folder.0.join("log");
            let _ = fs::remove_file(&log);
            let status = Command::new("sh")
                .args(["-c", &format!("{tools}{}", plan.build)])
                .current_dir(&folder.0)
                .status();
            assert!(status.unwrap().success());
            let log = fs::read_to_string(log).unwrap();
            assert_eq!(log.lines().collect::<Vec<_>>(), expected);
        };
        let build = "App id={udid}";
        run(&["npm", "prebuild", "pod", build]);
        run(&[build]);
        fs::write(folder.0.join("app.json"), "{\"a\":1}").unwrap();
        run(&["prebuild", "pod", build]);
        fs::write(folder.0.join("package.json"), format!("{package} ")).unwrap();
        run(&["npm", "prebuild", "pod", build]);
    }

    #[test]
    fn other_projects_say_how_to_build_them() {
        let folder = Folder::new("custom", &[("Main.swift", "")]);
        let custom = Request {
            path: &folder.0,
            root: None,
            custom: Some(("make app", "out\\App.app\\")),
            more: &[],
            watch: false,
        };
        let found = find(&custom).unwrap();
        assert_eq!(found.plan.build, "make app");
        assert_eq!(found.plan.products, "out/App.app");
        assert_eq!((found.root, &*found.folder), (folder.0.clone(), ""));
        assert!(folder.find("", false).is_err());
        assert!(folder.find("missing", false).is_err());
    }
}
