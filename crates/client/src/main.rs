//! `rsim`: shows and controls the iOS Simulators of a Mac.

// Without this, Windows opens a terminal next to the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apps;
mod bridge;
mod clipboard;
mod discovery;
mod finger;
mod installer;
mod keyboard;
mod project;
mod remote;
mod settings;
mod ssh;
mod stream;
mod theme;
mod toast;
mod views;

use std::{
    io::{self, BufReader},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use clap::{Parser, Subcommand};
use eframe::egui;

use remote::{Options, Remote};
use settings::Settings;

/// Show and control the iOS Simulators of a Mac.
#[derive(Parser)]
#[command(version, args_conflicts_with_subcommands = true)]
struct Cli {
    /// The Mac to connect to, as `host`, `user@host` or `user@host:port`
    host: Option<String>,
    /// Use the agent that is here on the Mac, relative to the home folder, instead of installing it
    #[arg(long)]
    agent: Option<String>,
    /// Shrink the video to this many pixels. Screenshots always have the native resolution
    #[arg(long, default_value_t = 1600)]
    max_height: u32,
    /// Where to save screenshots [default: RemoteSimulator in your pictures folder]
    #[arg(long)]
    screenshots: Option<PathBuf>,
    /// Keep the settings and the trusted Macs in this folder, to try the app without changing yours
    #[arg(long, hide = true, global = true)]
    data: Option<PathBuf>,
    /// Do not open a window, and let another program show the simulators
    #[arg(long, hide = true)]
    bridge: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Build a project of this computer on the Mac, and open it in a simulator
    Run(project::Args),
}

fn main() -> Result<()> {
    use_terminal();
    let cli = Cli::parse();
    let home = dirs::home_dir().context("this user has no home folder")?;
    let pictures = || dirs::picture_dir().unwrap_or_else(|| home.clone());
    let (agent, bundled_agent) = match cli.agent {
        Some(agent) => (agent, None),
        None => (installer::agent_path(), Some(installer::bundled_agent()?)),
    };
    let options = Options {
        agent,
        bundled_agent,
        max_height: cli.max_height,
        screenshots: cli
            .screenshots
            .unwrap_or_else(|| pictures().join("RemoteSimulator")),
        // The same file as `ssh`, so that a Mac is trusted only once.
        known_hosts: match &cli.data {
            Some(data) => data.join("known_hosts"),
            None => home.join(".ssh").join("known_hosts"),
        },
        video: None,
    };
    let runtime = tokio::runtime::Runtime::new()?;
    let handle = runtime.handle().clone();
    if cli.bridge {
        let input = BufReader::new(io::stdin());
        let result = bridge::run(handle, options, input, io::stdout());
        // Leaves time to say goodbye to the Mac.
        runtime.shutdown_timeout(Duration::from_millis(500));
        return result;
    }
    let settings = cli
        .data
        .or_else(|| dirs::config_dir().map(|folder| folder.join("rsim")));
    let mut settings = Settings::load(settings.map(|folder| folder.join("settings.json")));
    if let Some(Command::Run(args)) = cli.command {
        return runtime.block_on(project::run(args, options, &mut settings));
    }

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))?;
    let icon = Arc::new(icon);

    let result = eframe::run_native(
        "RemoteSimulator",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_icon(icon.clone())
                .with_inner_size(app::WINDOW)
                .with_min_inner_size([320.0, 360.0]),
            // All the windows share a thread, and waiting for the monitor in one of them would
            // leave the others without time to draw. The video already limits how often they do.
            glow_options: eframe::egui_glow::GlowConfiguration {
                vsync: false,
                ..Default::default()
            },
            ..Default::default()
        },
        Box::new(move |creation| {
            let context = &creation.egui_ctx;
            let remote = Remote::new(handle, options, Arc::new(context.clone()));
            let app = app::App::new(context, remote, settings, cli.host, icon);
            Ok(Box::new(app))
        }),
    );
    // Leaves time to say goodbye to the Mac.
    runtime.shutdown_timeout(Duration::from_millis(500));
    result.map_err(|error| anyhow!("could not open the window: {error}"))
}

/// Lets `--help` and errors appear in the terminal that started the app, if there is one.
fn use_terminal() {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }
        const PARENT: u32 = u32::MAX;
        // SAFETY: it has no requirements, and fails harmlessly without a terminal.
        unsafe { AttachConsole(PARENT) };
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
