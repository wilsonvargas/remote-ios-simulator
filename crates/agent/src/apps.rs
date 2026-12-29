//! Installs apps in a simulator.

use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process,
};

use anyhow::{Context, Result, bail, ensure};

use crate::simctl;

/// How deep in an archive the app can be. In an `.ipa` it is in `Payload`.
const DEPTH: u32 = 3;

/// A folder that is removed when it is no longer needed.
struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Result<Self> {
        let folder = env::temp_dir().join(format!("rsim-app-{}", process::id()));
        fs::create_dir_all(&folder).context("could not create a temporary folder")?;
        Ok(Self(folder))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Installs an `.app` folder, or an archive with one, and returns the name of the app.
pub fn install(udid: &str, path: &Path) -> Result<String> {
    if path.is_dir() {
        return install_app(udid, path);
    }
    let workspace = Workspace::new()?;
    install_archive(udid, path, &workspace)
}

/// Like `install`, with an archive of `size` bytes that arrives as `input`.
pub fn install_from(udid: &str, input: &mut impl Read, size: u64) -> Result<String> {
    let workspace = Workspace::new()?;
    let archive = workspace.0.join("archive");
    let mut file = fs::File::create(&archive)?;
    let received = io::copy(input, &mut file).context("could not save the app")?;
    ensure!(received == size, "the app did not arrive complete");
    install_archive(udid, &archive, &workspace)
}

fn install_archive(udid: &str, archive: &Path, workspace: &Workspace) -> Result<String> {
    let contents = workspace.0.join("contents");
    fs::create_dir_all(&contents)?;
    // The one in macOS recognizes the format, zip included.
    simctl::run("tar", &["-xf", text(archive)?, "-C", text(&contents)?])
        .context("could not open the archive")?;
    let app = find_app(&contents)?.context("there is no .app in the archive")?;
    install_app(udid, &app)
}

fn install_app(udid: &str, app: &Path) -> Result<String> {
    let info = app.join("Info.plist");
    ensure!(info.is_file(), "{} is not an iOS app", app.display());
    let platforms = simctl::run(
        "plutil",
        &[
            "-extract",
            "CFBundleSupportedPlatforms",
            "json",
            "-o",
            "-",
            text(&info)?,
        ],
    );
    // Without that list, `simctl` decides.
    if platforms.is_ok_and(|platforms| !platforms.contains("iPhoneSimulator")) {
        bail!("this app was built for real devices; build it for the simulator");
    }
    make_executable(app, &info)?;
    simctl::run("xcrun", &["simctl", "install", udid, text(app)?])?;
    Ok(name(app))
}

/// Opens an app that is installed, again if it was already open.
pub fn launch(udid: &str, app: &Path) -> Result<()> {
    let info = app.join("Info.plist");
    let bundle = read_info(&info, "CFBundleIdentifier").context("the app has no identifier")?;
    simctl::run(
        "xcrun",
        &[
            "simctl",
            "launch",
            "--terminate-running-process",
            udid,
            &bundle,
        ],
    )
    .map(drop)
}

/// A text of the `Info.plist` of an app.
fn read_info(info: &Path, key: &str) -> Result<String> {
    let value = simctl::run("plutil", &["-extract", key, "raw", "-o", "-", text(info)?])?;
    Ok(value.trim().to_owned())
}

/// Windows does not keep this permission, neither in folders nor in archives.
fn make_executable(app: &Path, info: &Path) -> Result<()> {
    let program = read_info(info, "CFBundleExecutable")
        .context("the app does not say which its program is")?;
    let program = app.join(program);
    ensure!(program.is_file(), "the app has no program");
    simctl::run("chmod", &["+x", text(&program)?]).map(drop)
}

/// The app that is closest to the top of a folder.
fn find_app(folder: &Path) -> Result<Option<PathBuf>> {
    let mut level = vec![folder.to_owned()];
    for _ in 0..DEPTH {
        let mut folders = Vec::new();
        for folder in &level {
            for entry in fs::read_dir(folder)? {
                let entry = entry?;
                // macOS puts a copy of the names there, without the contents.
                if entry.file_type()?.is_dir() && entry.file_name() != "__MACOSX" {
                    folders.push(entry.path());
                }
            }
        }
        folders.sort();
        let is_app = |path: &&PathBuf| path.extension().is_some_and(|extension| extension == "app");
        let mut apps = folders.iter().filter(is_app);
        if let Some(app) = apps.next() {
            ensure!(
                apps.next().is_none(),
                "there are several apps in the archive"
            );
            return Ok(Some(app.clone()));
        }
        level = folders;
    }
    Ok(None)
}

fn name(app: &Path) -> String {
    let name = app.file_stem().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().context("the path is not valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_in_an_archive() {
        let folder = env::temp_dir().join(format!("rsim-find-{}", process::id()));
        let _ = fs::remove_dir_all(&folder);
        let find = |paths: &[&str]| {
            for path in paths {
                fs::create_dir_all(folder.join(path)).unwrap();
            }
            let found = find_app(&folder);
            fs::remove_dir_all(&folder).unwrap();
            found.map(|app| app.map(|app| name(&app)))
        };
        // Extensions and watch apps are inside of the main one.
        let app = find(&["Main.app/Watch/Other.app", "__MACOSX/Main.app"]);
        assert_eq!(app.unwrap(), Some("Main".into()));
        let app = find(&["Payload/My app.app"]);
        assert_eq!(app.unwrap(), Some("My app".into()));
        assert_eq!(find(&["a/b/c/Deep.app"]).unwrap(), None);
        assert!(find(&["One.app", "Two.app"]).is_err());
    }
}
