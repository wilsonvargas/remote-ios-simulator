mod apps;
#[cfg(target_os = "macos")]
mod encoder;
#[cfg(any(test, target_os = "macos"))]
mod h264;
mod project;
#[cfg(target_os = "macos")]
mod screen;
mod simctl;
#[cfg(target_os = "macos")]
mod simulator;
#[cfg(target_os = "macos")]
mod stream;
mod touch;

use std::{io, path::PathBuf, process, time::Duration};

use anyhow::Result;
use clap::{Parser, Subcommand};
use rsim_protocol::{Orientation, Point};

use project::Project;
use touch::TransportKind;

/// Drives the iOS Simulator on this Mac.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Report the Xcode setup and which touch transport it needs
    Doctor,
    /// List the available simulators
    List {
        #[arg(long)]
        json: bool,
    },
    /// Boot a simulator and wait until it is ready
    Boot { udid: String },
    /// Shut a simulator down
    Shutdown { udid: String },
    /// Save a PNG of the screen at native resolution
    Screenshot {
        output: PathBuf,
        #[arg(long)]
        udid: Option<String>,
    },
    /// Stream the screen to a client and take its touches, over standard input and output
    Stream {
        /// Defaults to the only booted simulator
        #[arg(long)]
        udid: Option<String>,
        /// Shrink the video to this many pixels
        #[arg(long, default_value_t = 1600)]
        max_height: usize,
    },
    /// Press the home button
    Home {
        #[command(flatten)]
        target: Target,
    },
    /// Press a key, given its number in the keyboard page of the USB HID usage tables (4 is A)
    Key {
        usage: u8,
        #[command(flatten)]
        target: Target,
    },
    /// Put a text in the simulator's clipboard
    Copy {
        text: String,
        /// Defaults to the only booted simulator
        #[arg(long)]
        udid: Option<String>,
    },
    /// Install an app that was built for the simulator
    Install {
        /// An `.app` folder, or an archive with one
        #[arg(required_unless_present = "size")]
        app: Option<PathBuf>,
        /// Read an archive with this many bytes from the standard input
        #[arg(long, conflicts_with = "app")]
        size: Option<u64>,
        /// Defaults to the only booted simulator
        #[arg(long)]
        udid: Option<String>,
    },
    /// Keep, build and open the projects that `rsim run` sends
    #[command(subcommand, hide = true)]
    Project(ProjectCommand),
    /// Turn the device
    Rotate {
        #[arg(value_enum)]
        to: Turn,
        /// Defaults to the only booted simulator
        #[arg(long)]
        udid: Option<String>,
    },
    /// Move two fingers apart, or together
    Pinch {
        #[arg(long)]
        close: bool,
        /// Duration in milliseconds
        #[arg(long, default_value_t = 400)]
        ms: u64,
        #[command(flatten)]
        target: Target,
    },
    /// Tap a point, given as fractions of the screen (0.5 0.5 is the center)
    Tap {
        #[arg(value_parser = coordinate)]
        x: f64,
        #[arg(value_parser = coordinate)]
        y: f64,
        #[command(flatten)]
        target: Target,
    },
    /// Drag from one point to another, given as fractions of the screen
    Swipe {
        #[arg(value_parser = coordinate)]
        x1: f64,
        #[arg(value_parser = coordinate)]
        y1: f64,
        #[arg(value_parser = coordinate)]
        x2: f64,
        #[arg(value_parser = coordinate)]
        y2: f64,
        /// Duration of the drag in milliseconds
        #[arg(long, default_value_t = 300)]
        ms: u64,
        #[command(flatten)]
        target: Target,
    },
}

#[derive(Subcommand)]
enum ProjectCommand {
    /// List the files that were received, in JSON
    Files { name: String },
    /// Receive a line with all the files in JSON, and then an archive with the ones that changed
    Update {
        name: String,
        /// The bytes of the archive
        #[arg(long)]
        size: u64,
    },
    /// Run a command until it ends or the standard input does
    Run {
        name: String,
        command: String,
        /// Where to run it, inside of the project
        #[arg(long, default_value = "")]
        folder: String,
    },
    /// Install the app that is in this folder of the project, and open it
    Open {
        name: String,
        products: String,
        #[arg(long)]
        udid: String,
    },
    /// Print the environment variables
    Environment,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Turn {
    Portrait,
    LandscapeLeft,
    UpsideDown,
    LandscapeRight,
}

impl From<Turn> for Orientation {
    fn from(turn: Turn) -> Self {
        match turn {
            Turn::Portrait => Self::Portrait,
            Turn::LandscapeLeft => Self::LandscapeLeft,
            Turn::UpsideDown => Self::UpsideDown,
            Turn::LandscapeRight => Self::LandscapeRight,
        }
    }
}

#[derive(clap::Args)]
struct Target {
    /// Defaults to the only booted simulator
    #[arg(long)]
    udid: Option<String>,
    /// Defaults to the one the installed CoreSimulator needs
    #[arg(long, value_enum)]
    transport: Option<TransportKind>,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Doctor => doctor(),
        Command::List { json } => list(json),
        Command::Boot { udid } => simctl::boot(&udid),
        Command::Shutdown { udid } => simctl::shutdown(&udid),
        Command::Screenshot { output, udid } => {
            simctl::screenshot(&simctl::find(udid.as_deref())?.udid, &output)
        }
        Command::Stream { udid, max_height } => stream(udid.as_deref(), max_height),
        Command::Home { target } => {
            let mut session = connect(target)?;
            session.transport.press_home()?;
            session.transport.flush()
        }
        Command::Key { usage, target } => {
            let mut session = connect(target)?;
            session.transport.send_key(usage, true)?;
            session.transport.send_key(usage, false)?;
            session.transport.flush()
        }
        Command::Copy { text, udid } => simctl::copy(&simctl::find(udid.as_deref())?.udid, &text),
        Command::Install { app, size, udid } => {
            let udid = simctl::find(udid.as_deref())?.udid;
            let name = match (app, size) {
                (Some(app), _) => apps::install(&udid, &app)?,
                (None, size) => {
                    apps::install_from(&udid, &mut io::stdin().lock(), size.unwrap_or_default())?
                }
            };
            println!("{name}");
            Ok(())
        }
        Command::Project(command) => project(command),
        Command::Rotate { to, udid } => {
            touch::rotate(&simctl::find(udid.as_deref())?.udid, to.into())
        }
        Command::Pinch { close, ms, target } => {
            let (steps, interval) = touch::pacing(Duration::from_millis(ms));
            gesture(target, &touch::pinch(!close, steps), interval)
        }
        Command::Tap { x, y, target } => {
            gesture(target, &touch::tap(point(x, y)?), Duration::from_millis(60))
        }
        Command::Swipe {
            x1,
            y1,
            x2,
            y2,
            ms,
            target,
        } => {
            let (steps, interval) = touch::pacing(Duration::from_millis(ms));
            let events = touch::swipe(point(x1, y1)?, point(x2, y2)?, steps);
            gesture(target, &events, interval)
        }
    }
}

fn project(command: ProjectCommand) -> Result<()> {
    match command {
        ProjectCommand::Files { name } => {
            let files = Project::new(&name)?.files();
            println!("{}", serde_json::to_string(&files)?);
            Ok(())
        }
        ProjectCommand::Update { name, size } => {
            Project::new(&name)?.update(&mut io::stdin().lock(), size)
        }
        ProjectCommand::Run {
            name,
            command,
            folder,
        } => {
            let status = Project::new(&name)?.run(&folder, &command, io::stdin())?;
            process::exit(status.code().unwrap_or(1));
        }
        ProjectCommand::Open {
            name,
            products,
            udid,
        } => {
            println!("{}", Project::new(&name)?.open(&products, &udid)?);
            Ok(())
        }
        ProjectCommand::Environment => project::print_environment(),
    }
}

#[cfg(target_os = "macos")]
fn stream(udid: Option<&str>, max_height: usize) -> Result<()> {
    stream::run(udid, max_height)
}

#[cfg(not(target_os = "macos"))]
fn stream(_: Option<&str>, _: usize) -> Result<()> {
    anyhow::bail!("the agent only drives simulators on macOS")
}

fn list(json: bool) -> Result<()> {
    let devices = simctl::list()?;
    if json {
        println!("{}", serde_json::to_string(&devices)?);
        return Ok(());
    }
    for d in devices {
        let mark = if d.booted { '*' } else { ' ' };
        println!("{mark} {}  {} ({})", d.udid, d.name, d.runtime);
    }
    Ok(())
}

fn connect(target: Target) -> Result<touch::Session> {
    let device = simctl::find(target.udid.as_deref())?;
    anyhow::ensure!(device.booted, "{} is not booted", device.name);
    let session = touch::connect(&device.udid, target.transport)?;
    println!(
        "{} over {:?}, connected in {:?}",
        device.name, session.kind, session.connect_time
    );
    Ok(session)
}

fn gesture(target: Target, events: &[touch::TouchEvent], interval: Duration) -> Result<()> {
    let mut session = connect(target)?;
    let stats = touch::play(session.transport.as_mut(), events, interval)?;
    println!(
        "sent {} events; hand-off avg {:?}, max {:?} (does not include the simulator's reaction)",
        stats.count,
        stats.total / stats.count.max(1),
        stats.max
    );
    Ok(())
}

fn doctor() -> Result<()> {
    let show = |label: &str, value: Result<String>| match value {
        Ok(v) => println!("{label}: {}", v.trim().replace('\n', ", ")),
        Err(e) => println!("{label}: ERROR {e:#}"),
    };
    show("macOS", simctl::run("sw_vers", &["-productVersion"]));
    show("Xcode", simctl::run("xcodebuild", &["-version"]));
    show("Developer dir", touch::developer_dir());
    let version = touch::core_simulator_version();
    if let Ok(v) = &version {
        println!("Touch transport: {:?}", touch::default_transport(v));
    }
    show("CoreSimulator", version);
    show("Booted simulators", booted_names());
    Ok(())
}

fn booted_names() -> Result<String> {
    let names: Vec<_> = simctl::list()?
        .into_iter()
        .filter(|d| d.booted)
        .map(|d| d.name)
        .collect();
    Ok(if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    })
}

fn point(x: f64, y: f64) -> Result<Point> {
    Point::try_from((x, y)).map_err(anyhow::Error::msg)
}

fn coordinate(text: &str) -> Result<f64, String> {
    let value: f64 = text.parse().map_err(|_| "not a number".to_owned())?;
    if (0.0..=1.0).contains(&value) {
        Ok(value)
    } else {
        Err("must be between 0.0 and 1.0".into())
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        super::Cli::command().debug_assert();
    }
}
