//! `rsim`: a window that shows and controls an iOS Simulator running on a Mac.

mod app;
mod connection;
mod finger;

use std::path::PathBuf;

use anyhow::{Result, anyhow, ensure};
use clap::Parser;
use eframe::egui;

use connection::{Connection, Options};

/// Show and control an iOS Simulator that runs on a Mac.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// The Mac, as `user@host` or a name from your SSH configuration
    host: String,
    /// Defaults to the only booted simulator
    #[arg(long)]
    udid: Option<String>,
    /// Where the agent is on the Mac, relative to the home folder
    #[arg(long, default_value = "RemoteSimulator/target/release/rsim-agent")]
    agent: String,
    /// Shrink the video to this many pixels. Screenshots always have the native resolution
    #[arg(long, default_value_t = 1600)]
    max_height: u32,
    /// The SSH program to use
    #[arg(long, default_value = "ssh")]
    ssh: PathBuf,
    /// Where to save screenshots [default: RemoteSimulator in your pictures folder]
    #[arg(long)]
    screenshots: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // ssh would read it as an option, and some of those run commands.
    ensure!(!cli.host.starts_with('-'), "the host cannot start with `-`");
    let options = Options {
        host: cli.host,
        udid: cli.udid,
        agent: cli.agent,
        max_height: cli.max_height,
        ssh: cli.ssh,
        screenshots: cli.screenshots.unwrap_or_else(|| {
            dirs::picture_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("RemoteSimulator")
        }),
    };

    // Started before the window, so that ssh can ask for a password in the terminal.
    let connection = Connection::open(options)?;
    let window = egui::ViewportBuilder::default().with_inner_size([420.0, 900.0]);
    eframe::run_native(
        "RemoteSimulator",
        eframe::NativeOptions {
            viewport: window,
            ..Default::default()
        },
        Box::new(|context| {
            connection.repaint_with(context.egui_ctx.clone());
            Ok(Box::new(app::App::new(connection)))
        }),
    )
    .map_err(|error| anyhow!("could not open the window: {error}"))
}
