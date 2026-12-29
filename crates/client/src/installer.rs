//! Puts the agent on the Mac, so that nobody has to install it by hand.

use std::{env, fs, path::Path, path::PathBuf};

use anyhow::{Context, Result};

use crate::ssh::{Ssh, quote, refused};

/// The agent for macOS that comes next to the app in the release packages.
const BUNDLED: &str = "rsim-agent-macos";
/// What the agent of this version answers to `--version`.
const VERSION: &str = concat!("rsim-agent ", env!("CARGO_PKG_VERSION"));

/// Prints the system and the version of the agent at `$1`, if it is there and works.
const CHECK: &str = r#"uname -s; "$1" --version 2>/dev/null; true"#;
/// Saves the standard input, which has `$2` bytes, as the agent at `$1`.
///
/// It only gets its name once it is complete, even if the connection is lost halfway. The size is
/// not quoted because macOS prints spaces before it.
const INSTALL: &str = r#"set -e
new="$1.$$"
trap 'rm -f "$new"' EXIT
mkdir -p "$(dirname "$1")"
cat > "$new"
[ $(wc -c < "$new") -eq "$2" ]
chmod 755 "$new"
mv -f "$new" "$1""#;

/// Where the app keeps the agent on the Mac, relative to the home folder.
///
/// Each version has its own file, so computers with different versions can share a Mac.
pub fn agent_path() -> String {
    format!(
        "Library/Application Support/RemoteSimulator/rsim-agent-{}",
        env!("CARGO_PKG_VERSION")
    )
}

/// Where the agent to install is on this computer. It may not exist.
pub fn bundled_agent() -> Result<PathBuf> {
    let app = env::current_exe().context("could not find the folder of the app")?;
    Ok(app.with_file_name(BUNDLED))
}

/// Copies `bundled` to `agent` on the Mac, unless this version is already there.
pub async fn ensure(
    ssh: &Ssh,
    agent: &str,
    bundled: &Path,
    installing: impl FnOnce(),
) -> Result<()> {
    let check = script(CHECK, &[agent]);
    let answer = ssh.run(&check).await?;
    if has_line(&answer, VERSION) {
        return Ok(());
    }
    if !has_line(&answer, "Darwin") {
        return Err(refused("That computer is not a Mac"));
    }
    let Ok(program) = fs::read(bundled) else {
        return Err(refused(format!(
            "The Mac does not have the agent {}, and {} is missing. Download the app again, or say \
             where the agent is on the Mac with --agent",
            env!("CARGO_PKG_VERSION"),
            bundled.display()
        )));
    };
    installing();
    let size = program.len().to_string();
    ssh.run_with_input(&script(INSTALL, &[agent, &size]), program)
        .await
        .context("could not copy the agent to the Mac")?;
    if !has_line(&ssh.run(&check).await?, VERSION) {
        return Err(refused(format!(
            "The agent was copied to the Mac, but it does not work there. To see why, run this on \
             the Mac: ~/{} --version",
            quote(agent)
        )));
    }
    Ok(())
}

/// The command that runs a script with these arguments, whatever the user's shell is.
fn script(text: &str, arguments: &[&str]) -> String {
    let mut command = format!("/bin/sh -c {} sh", quote(text));
    for argument in arguments {
        command.push(' ');
        command.push_str(&quote(argument));
    }
    command
}

/// Looks for a whole line, because the login shell may print others.
fn has_line(output: &str, wanted: &str) -> bool {
    output.lines().any(|line| line.trim() == wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_has_to_be_exactly_the_same() {
        assert!(has_line(&format!("Welcome!\nDarwin\n{VERSION}\n"), VERSION));
        assert!(!has_line(&format!("Darwin\n{VERSION}1\n"), VERSION));
        assert!(!has_line("Darwin\n", VERSION));
    }

    /// Runs the real scripts, as the Mac would.
    #[cfg(unix)]
    #[test]
    fn the_scripts_install_only_a_complete_agent() {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };

        let home = env::temp_dir().join(format!("rsim-installer-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let run = |command: &str, input: &[u8]| {
            let mut child = Command::new("sh")
                .args(["-c", command])
                .current_dir(&home)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            // It may end without reading everything.
            let _ = child.stdin.take().unwrap().write_all(input);
            let output = child.wait_with_output().unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            (output.status.success(), text)
        };
        let agent = agent_path();
        let folder = home.join(&agent).parent().unwrap().to_owned();
        let files = || fs::read_dir(&folder).unwrap().count();
        let check = script(CHECK, &[&agent]);
        let program = format!("#!/bin/sh\necho {VERSION}\n");
        let install = script(INSTALL, &[&agent, &program.len().to_string()]);

        let (worked, answer) = run(&check, b"");
        assert!(worked && !has_line(&answer, VERSION));

        assert!(!run(&install, &program.as_bytes()[..10]).0);
        assert_eq!(files(), 0);

        // The second time it replaces the first one.
        for _ in 0..2 {
            assert!(run(&install, program.as_bytes()).0);
            assert_eq!(files(), 1);
            let (worked, answer) = run(&check, b"");
            assert!(worked && has_line(&answer, VERSION));
        }
        fs::remove_dir_all(home).unwrap();
    }
}
