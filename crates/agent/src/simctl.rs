//! Wrapper around `xcrun simctl`, Apple's supported way to manage simulators.

use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};
use rsim_protocol::Device;
use serde::Deserialize;

#[derive(Deserialize)]
struct DeviceList {
    devices: BTreeMap<String, Vec<RawDevice>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDevice {
    udid: String,
    name: String,
    state: String,
    #[serde(default)]
    is_available: bool,
}

pub fn list() -> Result<Vec<Device>> {
    parse_devices(&run("xcrun", &["simctl", "list", "devices", "--json"])?)
}

/// Boots the device if needed and waits until it is usable.
pub fn boot(udid: &str) -> Result<()> {
    run("xcrun", &["simctl", "bootstatus", udid, "-b"]).map(drop)
}

/// Shuts the device down, if it is not already.
pub fn shutdown(udid: &str) -> Result<()> {
    match run("xcrun", &["simctl", "shutdown", udid]) {
        // simctl fails when there is nothing to do, with a message that is not meant for programs.
        Err(error) if find(Some(udid))?.booted => Err(error),
        _ => Ok(()),
    }
}

/// Saves a PNG at the device's native resolution.
pub fn screenshot(udid: &str, path: &Path) -> Result<()> {
    let path = path
        .to_str()
        .context("the output path is not valid UTF-8")?;
    run(
        "xcrun",
        &["simctl", "io", udid, "screenshot", "--type=png", path],
    )
    .map(drop)
}

/// Puts a text in the device's clipboard.
pub fn copy(udid: &str, text: &str) -> Result<()> {
    let mut child = Command::new("xcrun")
        .args(["simctl", "pbcopy", udid])
        // Without a UTF-8 locale, which SSH may not set, the text could be read as another encoding.
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not run `xcrun`; the agent needs macOS with Xcode")?;
    // Taking it closes the input at the end, which is what `pbcopy` waits for.
    let written = child
        .stdin
        .take()
        .context("`simctl pbcopy` has no input")?
        .write_all(text.as_bytes());
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("could not copy the text: {}", stderr.trim());
    }
    written.context("could not copy the text")
}

/// The device named by `udid`, or the only booted one when it is omitted.
pub fn find(udid: Option<&str>) -> Result<Device> {
    select(list()?, udid)
}

/// Runs a command to completion and returns its standard output.
pub fn run(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("could not run `{program}`; the agent needs macOS with Xcode"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("`{program} {}` failed: {}", args.join(" "), stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_devices(json: &str) -> Result<Vec<Device>> {
    let list: DeviceList = serde_json::from_str(json).context("unexpected `simctl list` output")?;
    Ok(list
        .devices
        .into_iter()
        .flat_map(|(runtime, devices)| {
            let runtime = runtime_name(&runtime);
            devices
                .into_iter()
                .filter(|d| d.is_available)
                .map(move |d| Device {
                    booted: d.state == "Booted",
                    udid: d.udid,
                    name: d.name,
                    runtime: runtime.clone(),
                })
        })
        .collect())
}

/// `com.apple.CoreSimulator.SimRuntime.iOS-26-2` -> `iOS 26.2`
fn runtime_name(identifier: &str) -> String {
    let short = identifier.rsplit('.').next().unwrap_or(identifier);
    match short.split_once('-') {
        Some((os, version)) => format!("{os} {}", version.replace('-', ".")),
        None => short.to_owned(),
    }
}

fn select(devices: Vec<Device>, udid: Option<&str>) -> Result<Device> {
    if let Some(udid) = udid {
        return devices
            .into_iter()
            .find(|d| d.udid.eq_ignore_ascii_case(udid))
            .with_context(|| format!("no available simulator has the UDID {udid}"));
    }
    let mut booted = devices.into_iter().filter(|d| d.booted);
    match (booted.next(), booted.next()) {
        (Some(device), None) => Ok(device),
        (None, _) => bail!("no simulator is booted; run `rsim-agent boot <UDID>` first"),
        (Some(_), Some(_)) => bail!("several simulators are booted; choose one with --udid"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{"devices":{
        "com.apple.CoreSimulator.SimRuntime.iOS-26-2":[
            {"udid":"AAAA","name":"iPhone 17","state":"Booted","isAvailable":true,"extra":1},
            {"udid":"BBBB","name":"iPad Air","state":"Shutdown","isAvailable":true}],
        "com.apple.CoreSimulator.SimRuntime.iOS-15-0":[
            {"udid":"CCCC","name":"Old","state":"Shutdown","isAvailable":false}]}}"#;

    #[test]
    fn parses_available_devices() {
        let devices = parse_devices(JSON).unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].runtime, "iOS 26.2");
        assert!(devices[0].booted && !devices[1].booted);
    }

    #[test]
    fn selects_by_udid_or_the_only_booted_device() {
        let devices = parse_devices(JSON).unwrap();
        assert_eq!(select(devices.clone(), None).unwrap().udid, "AAAA");
        assert_eq!(select(devices.clone(), Some("bbbb")).unwrap().udid, "BBBB");
        assert!(select(devices.clone(), Some("ZZZZ")).is_err());
        assert!(select(vec![], None).is_err());
        let all_booted = devices
            .into_iter()
            .map(|d| Device { booted: true, ..d })
            .collect();
        assert!(select(all_booted, None).is_err());
    }
}
