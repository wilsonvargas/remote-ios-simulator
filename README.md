<div align="center">

<img src="crates/client/assets/icon.png" alt="" width="112">

# RemoteSimulator

**Use the iOS Simulators of a Mac from Windows or Linux, in their own windows or in a tab of Visual Studio Code.**

[![CI](https://github.com/wilsonvargas/remote-ios-simulator/actions/workflows/ci.yml/badge.svg)](https://github.com/wilsonvargas/remote-ios-simulator/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![VS Code Marketplace](https://img.shields.io/badge/VS%20Code-Marketplace-blue.svg)](https://marketplace.visualstudio.com/items?itemName=wilsonvargas.remote-simulator)

</div>

The simulators run on a Mac with Xcode. RemoteSimulator shows their screens on your computer, and sends
back your touches, your keyboard and your clipboard. It works with any app built for the simulator, no
matter which framework or IDE you use.

- [Features](#features)
- [Requirements](#requirements)
- [Installation](#installation)
- [Getting started](#getting-started)
- [Using a simulator](#using-a-simulator)
- [Running your project](#running-your-project)
- [Visual Studio Code](#visual-studio-code)
- [Command-line options](#command-line-options)
- [Security and privacy](#security-and-privacy)
- [Troubleshooting](#troubleshooting)
- [How it works](#how-it-works)
- [Limitations](#limitations)
- [Code signing policy](#code-signing-policy)
- [Development](#development)
- [License](#license)

## Features

- **Live screen**, encoded as H.264 by the hardware of the Mac, at up to 60 frames per second.
- **Touch, drag, pinch and turn** with the mouse.
- **Your keyboard**, including iOS shortcuts such as ⌘C and ⌘V.
- **Paste in the simulator** the text you copied on your computer.
- **Rotate** the device.
- **Run your project** from any editor: .NET MAUI, Flutter, React Native, Expo and others.
- **Install apps** by dropping them on the window.
- **Screenshots** at native resolution, saved on your computer.
- **Several simulators at once**, each in its own window.
- **Find your Mac** on the local network.
- **Nothing to install on the Mac**, and no open ports: everything travels over SSH.
- **An extension for Visual Studio Code**, to have the simulator next to your code.

## Requirements

| | |
|---|---|
| **Mac** | The full Xcode with at least one iOS Simulator, and Remote Login turned on. Apple silicon or Intel |
| **Windows** | Windows 10 or later, 64-bit |
| **Linux** | x86-64, with glibc 2.35 or later (such as Ubuntu 22.04), and X11 or Wayland |
| **Visual Studio Code** | 1.90 or later, only for the extension |
| **To run projects** | On the Mac, the tools that build them, such as .NET or Flutter |

Your computer has to reach the Mac over SSH.

## Installation

Download what you need from [Releases](https://github.com/wilsonvargas/remote-ios-simulator/releases):

| File | What it is |
|---|---|
| `rsim-windows-x64-setup.exe` | The installer for Windows |
| `rsim-windows-x64.zip` | The app for Windows, without an installer |
| `rsim-linux-x64.tar.gz` | The app for Linux |
| `rsim-vscode-win32-x64.vsix` | The Visual Studio Code extension, for Windows |
| `rsim-vscode-linux-x64.vsix` | The Visual Studio Code extension, for Linux |
| `rsim-agent-macos.tar.gz` | The program that runs on the Mac. You do not need it: the others include it |
| `SHA256SUMS` | The checksums of all of the above |

The app and the extension do not need each other.

### Windows

Run `rsim-windows-x64-setup.exe`. It installs the app only for your user, so it does not ask for an
administrator. To update, run the installer of the new version.

The installer is not signed, so Windows may say that it does not recognize the app. To continue, choose
**More info** and then **Run anyway**.

To use the app without installing it, extract the `.zip` and open `rsim.exe`. Keep `rsim-agent-macos` in
the same folder.

### Linux

```sh
tar -xzf rsim-linux-x64.tar.gz
./rsim-linux-x64/rsim
```

Keep `rsim-agent-macos` in the same folder as `rsim`.

### Visual Studio Code

Install [RemoteSimulator from the Marketplace](https://marketplace.visualstudio.com/items?itemName=wilsonvargas.remote-simulator), or search for
**RemoteSimulator** in the Extensions view.

To install a `.vsix` from Releases instead, open the command palette, run **Extensions: Install from VSIX…** and choose the file. You can also use a
terminal:

```sh
code --install-extension rsim-vscode-win32-x64.vsix
```

Do not double-click the `.vsix`. Windows may open it with the installer of Visual Studio, which is a
different program.

## Getting started

### 1. Prepare the Mac

1. Install Xcode, open it once, and make sure that it has an iOS Simulator.
2. Turn on **System Settings > General > Sharing > Remote Login**, and allow your user.

### 2. Connect

1. Open RemoteSimulator.
2. Write the address of the Mac, or press **Search** to look for it on your network.
3. Write your user and password on the Mac. Leave the password empty to use your SSH keys.
4. The first time, check the identity of the Mac and accept it, as with `ssh`.

The first connection also copies a small program, the agent, to the Mac. It takes a moment and only
happens once for each version.

### 3. Open a simulator

Choose one from the list. If it is off, it turns on. Each simulator opens in its own window.

Closing the window of a simulator turns it off. Closing the list, or disconnecting, turns off all the ones
you have open.

## Using a simulator

| Action | Mouse | Keyboard |
|---|---|---|
| Touch and drag | Left button | |
| Pinch and turn with two fingers | Drag with the right button | Hold Alt while dragging |
| Move two fingers together | Hold Shift and drag with the right button | Hold Alt+Shift while dragging |
| Rotate left | Left arrow button | Ctrl+Shift+L |
| Rotate right | Right arrow button | Ctrl+Shift+R |
| Go to the home screen | House button | Ctrl+Shift+H |
| Take a screenshot | Camera button | Ctrl+S |
| Install an app | Down arrow button, or drop the app on the window | |
| Type | | The keys go to the simulator |
| iOS shortcuts, such as ⌘C or ⌘V | | Ctrl instead of ⌘ |

### Keyboard

Keys are sent by their position. The characters they write depend on the keyboard layout of the
simulator, which may differ from the one of your computer.

### Clipboard

Copy some text on your computer and paste it in the simulator, with Ctrl+V or with the iOS menu. The text
is sent when the window of the simulator becomes active. Only text is sent, and only in that direction:
what you copy in the simulator stays there.

### Rotation

The whole device turns. If the open app does not support that orientation you see it sideways, as on a
real device. The home screen of the iPhone does that.

### Installing apps

You can install an `.app` folder, or a `.zip`, `.tar`, `.tar.gz` or `.ipa` file that contains one. The app has
to be **built for the simulator**: the ones built for real devices do not run in it.

On Linux with Wayland, use the button, because apps cannot be dropped on the window.

### Screenshots

They have the native resolution of the device, and are saved in the `RemoteSimulator` folder inside your
pictures folder. Use `--screenshots` to choose another one.

## Running your project

iOS apps can only be built on a Mac. `rsim run` copies your project to it, builds it there, and opens the
app in the simulator:

```sh
cd my-app
rsim run --mac ana@mac.local    # the first time
rsim run                        # then, it uses the last Mac
rsim run --watch                # updates the app whenever you save a file
```

It uses the simulator that is on. If there is none, it turns on an iPhone. Open that simulator in
RemoteSimulator to see it.

| Project | What the Mac needs | With `--watch`, when you save |
|---|---|---|
| .NET MAUI, .NET for iOS | The .NET SDK with the `maui` or `ios` workload | It is built and opened again |
| Flutter | Flutter and CocoaPods | Hot reload |
| React Native, Expo | Node.js and CocoaPods | Fast Refresh |
| Others | What your command uses | It is built and opened again |

Changes in native code or in dependencies always build the app again. Without `--watch`, React Native and
Expo apps are built in `Release`, because they do not have a server to load their code from.

For other projects, say how to build them on the Mac and where that leaves the app:

```sh
rsim run --command "xcodebuild -scheme App -sdk iphonesimulator -derivedDataPath out" \
         --app out/Build/Products/Debug-iphonesimulator
```

| Option | What it does |
|---|---|
| `PROJECT` | The folder of the project, or its `.csproj`. By default, the current folder |
| `--mac <USER@HOST>` | The Mac to use. By default, the last one |
| `--simulator <NAME>` | The name or the identifier of the simulator |
| `--watch` | Keeps running, and updates the app when a file changes |
| `--root <FOLDER>` | What to copy. By default, the Git repository or the solution of the project |
| `--command <COMMAND>`, `--app <PATH>` | How to build other projects, and where the app is left |
| `-- <ARGUMENTS>` | More arguments for the tool that builds it, such as `-- --dart-define KEY=value` |

There is no debugger with breakpoints.

### From your editor

In a terminal, `rsim` has to be in the `PATH`. The installer for Windows can add it. In Windows, use
`rsim.com` where the editor asks for a program: unlike `rsim.exe`, it waits until the app is open.

| Editor | Where |
|---|---|
| Visual Studio Code | The buttons of [the extension](#visual-studio-code) |
| Visual Studio | **Tools > External Tools**. Arguments: `run "$(ProjectDir)."`. Turn on **Use Output window** |
| Rider, Android Studio, IntelliJ | **Settings > Tools > External Tools**. Arguments: `run "$ProjectFileDir$"` |
| Others | Any terminal |

These windows cannot ask for a password. Use an SSH key without a passphrase, or put the password in the
`RSIM_PASSWORD` environment variable.

### What is copied

The files go to `~/Library/Caches/RemoteSimulator/projects` on the Mac, and the next times only the ones
that changed. Git folders, the results of builds and downloaded packages are not sent, but **files that Git
ignores are**, such as `.env`, because the app may need them. To leave out others, write them in a
`.rsimignore` file, with the format of a `.gitignore`.

## Visual Studio Code

The extension shows each simulator in a tab.

1. Open **RemoteSimulator** in the activity bar.
2. Choose **Search the Network**, or **Connect to a Mac** to write `user@host`.
3. Choose a simulator.

Touches, the keyboard and pasting work as in the app. You can also right-click an `.app` or an `.ipa` in the
explorer to install it. The play button of the list [runs your project](#running-your-project), and the one next
to it also updates the app whenever you save. Shortcuts that do not edit text, such as Ctrl+Shift+P, still work in Visual Studio
Code.

Unlike in the app, closing a tab leaves the simulator on. Use the button in the list to turn it off.

| Setting | What it does |
|---|---|
| `remoteSimulator.programPath` | Uses another `rsim` instead of the one in the extension |
| `remoteSimulator.programArguments` | Adds arguments for `rsim`, such as `--max-height` and `1200` |
| `remoteSimulator.runArguments` | Adds arguments for `rsim run`, such as `--` and `--flavor=dev` |

More in [vscode/README.md](vscode/README.md).

## Command-line options

```sh
rsim [OPTIONS] [HOST]
rsim run [OPTIONS] [PROJECT]
```

These are for the windows. For `rsim run`, see [Running your project](#running-your-project).

| Option | What it does |
|---|---|
| `HOST` | The Mac to connect to, as `host`, `user@host` or `user@host:port` |
| `--max-height <PIXELS>` | Shrinks the video to this height. Lower values use less network. The default is `1600` |
| `--screenshots <FOLDER>` | Saves the screenshots in this folder |
| `--agent <PATH>` | Uses the agent at this path on the Mac, instead of installing it |

## Security and privacy

- **Everything travels over one SSH connection.** The agent opens no ports on the Mac.
- **The identity of the Mac is checked** against `~/.ssh/known_hosts`, the same file that `ssh` uses.
- **The app never saves your password.** It only remembers the address and user of the last Macs. The
  extension saves the password only if you ask for it, in the credential store of your computer.
- **Your SSH keys** are only used when the password is empty: `id_ed25519`, `id_ecdsa` or `id_rsa`, from
  `~/.ssh`. Keys with a passphrase are skipped.
- **Your clipboard** is sent only to your Mac, and only its text, when you use the window of a simulator.
- **Your projects** are sent only to your Mac, and only when you run them. Building a project runs its code
  there with your user, so only run projects that you trust.
- **The network search** only runs when you ask for it. It tries the SSH port of the nearby addresses in
  your private networks.

## Troubleshooting

**The search does not find the Mac.** Check that Remote Login is on and that both computers are on the same
network. The search only covers nearby addresses and the standard SSH port, so in other cases write the
address yourself, as `host` or `host:port`.

**It asks for the full Xcode.** The Mac may be using only the command-line tools. Select Xcode on the Mac:

```sh
sudo xcode-select -s /Applications/Xcode.app
```

**The image is slow.** Reduce the video with `--max-height 1200`, and use a cable or a 5 GHz network if you
can.

**An app does not install.** Check that it was built for the simulator and not for a device.

**Something fails after updating Xcode.** Run `doctor`, as described below, and
[open an issue](https://github.com/wilsonvargas/remote-ios-simulator/issues) with what it says.

### Using the agent on the Mac

The agent also works on its own, in a terminal of the Mac:

```sh
cd ~/Library/Application\ Support/RemoteSimulator
./rsim-agent-1.1.0 doctor          # versions, and how touches will be sent
./rsim-agent-1.1.0 list            # simulators; * marks the ones that are on
./rsim-agent-1.1.0 tap 0.5 0.5
./rsim-agent-1.1.0 swipe 0.8 0.5 0.2 0.5
./rsim-agent-1.1.0 pinch           # moves two fingers apart; --close joins them
./rsim-agent-1.1.0 home
./rsim-agent-1.1.0 key 4           # the A key, by its number in the USB HID tables
./rsim-agent-1.1.0 copy 'hello'    # text to paste in the simulator
./rsim-agent-1.1.0 rotate landscape-left
./rsim-agent-1.1.0 install ~/MyApp.app
./rsim-agent-1.1.0 screenshot ~/screen.png
```

Coordinates are fractions of the screen: `0 0` is the top left corner and `1 1` the bottom right one.

### Uninstalling

- **Windows:** use **Settings > Apps**, or delete the folder if you used the `.zip`.
- **Linux:** delete the folder.
- **Mac:** delete `~/Library/Application Support/RemoteSimulator` and `~/Library/Caches/RemoteSimulator`.

## How it works

```
 Windows or Linux                               Mac
┌───────────────────┐                     ┌──────────────────────────────┐
│ rsim              │   touches, keys     │ rsim-agent                   │
│   its own windows │ ──────────────────► │   CoreSimulator, simctl      │
│   or the extension│        SSH          │                              │
│                   │ ◄────────────────── │   iOS Simulators             │
└───────────────────┘    H.264 video      └──────────────────────────────┘
```

**Agent.** The packages include `rsim-agent-macos`, a universal program for Apple silicon and Intel. When
connecting, the app checks whether its own version is already on the Mac, and copies it if not. Each
version has its own file, so computers with different versions can share a Mac.

**Screen.** The agent reads the surface where the simulator draws directly from CoreSimulator, so it does
not need the Screen Recording permission. It only sends an image when something changes. By default it
shrinks the video to 1600 pixels high, so that it can be decoded in time.

**Rotation.** The screen of a simulator never turns: apps draw sideways in it. RemoteSimulator turns the
image and the touches to match the device.

**Touches and keys.** Apple has no public API for them, so the agent chooses one of two ways:

| Transport | Xcode | How | Checked with a real simulator |
|---|---|---|---|
| `dtuhid` | 27 and later | XPC messages to `dtuhidd`, inside the simulator | Yes |
| `indigo` | 26 and earlier | Mach messages through SimulatorKit | Not yet: reports are welcome |

Both use private Apple APIs, so an update of Xcode can break them. They are based on the work of
[idb](https://github.com/facebook/idb); see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Limitations

- Home is the only device button.
- There is no sound.
- What you copy in the simulator does not reach your computer.
- Your projects are built on the Mac, which needs their tools. There is no debugger with breakpoints.

## Code signing policy

> The releases are not signed yet. The project is applying to SignPath Foundation, and this policy applies
> to the releases signed after it is accepted.

Free code signing provided by [SignPath.io](https://signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

- **What is signed:** the programs for Windows that this project builds, which are `rsim.exe`, `rsim.com`,
  the installer and the uninstaller.
- **How it is built:** GitHub Actions builds every release from the source code in this repository, with
  [this workflow](.github/workflows/release.yml).
- **Committers, reviewers and approvers:** [Wilson Vargas](https://github.com/wilsonvargas). Changes proposed
  by other people are reviewed before they are merged, and the signing of each release is approved by hand.

**Privacy.** This program will not transfer any information to other networked systems unless specifically
requested by the user or the person installing or operating it. It has no telemetry. It connects to the Mac
you choose, and sends it your input, the apps you install, the projects you run and, while you use the window of a simulator, the
text in your clipboard. See [Security and privacy](#security-and-privacy).

## Development

| Folder | What it has |
|---|---|
| `crates/protocol` | The messages between the agent and the clients |
| `crates/agent` | `rsim-agent`: controls and streams the simulators, on the Mac |
| `crates/client` | `rsim`: the app for Windows and Linux |
| `crates/launcher` | `rsim.com`: lets the terminals of Windows wait for `rsim` |
| `vscode` | The Visual Studio Code extension, which uses `rsim` without a window |
| `installer` | The installer for Windows |

You need [Rust](https://rustup.rs), and [Node.js](https://nodejs.org) 24 for the extension.

### Without a Mac

An example imitates a Mac with some simulators. The password is `mac`:

```sh
cargo run -p rsim --example fake_mac
cargo run -p rsim -- ana@127.0.0.1:2222 --agent rsim-agent
```

### With changes in the agent

Build it on the Mac and tell the app where it is. With `--agent`, the app installs nothing:

```sh
cargo build --release -p rsim-agent                                               # on the Mac
cargo run --release -p rsim -- --agent RemoteSimulator/target/release/rsim-agent  # on your computer
```

### Checks

The tests run on any system. From Windows or Linux, the code for macOS can be checked, but not linked or
run. `DOCS_RS=1` stops a dependency from trying to compile Objective-C:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test
rustup target add aarch64-apple-darwin
DOCS_RS=1 cargo clippy -p rsim-agent --target aarch64-apple-darwin --all-targets
```

For the extension, see [vscode/README.md](vscode/README.md).

### Releasing

1. Change `version` in `Cargo.toml` and in `vscode/package.json`. They have to match.
2. Push a tag with the same number, such as `v1.0.0`.
3. GitHub Actions builds the apps, the installer and the extension, and leaves them in a draft release.
4. Review the draft and publish it.

### Contributing

Issues and pull requests are welcome. If you report a problem, include your version of Xcode and what
`rsim-agent doctor` says.

## License

[MIT](LICENSE). The packages include the licenses of the dependencies.

This project is not affiliated with Apple. iOS, iPhone, Mac and Xcode are trademarks of Apple Inc.
