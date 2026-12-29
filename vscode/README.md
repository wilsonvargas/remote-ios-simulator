# RemoteSimulator for Visual Studio Code

Use the iOS Simulators of a Mac in a tab next to your code, from Windows or Linux.

If you downloaded the `.vsix` file, install it with **Extensions: Install from VSIX…** in the command
palette. Double-clicking it may open the installer of Visual Studio, which is a different program.

You need a Mac with Xcode that this computer can reach. On that Mac, turn on **Remote Login** in
System Settings > General > Sharing. There is nothing to install there: the extension copies a small
program the first time.

1. Open **RemoteSimulator** in the activity bar and choose **Search the Network**, or
   **Connect to a Mac** to write `user@host`.
2. Write your user and password on the Mac. Leave the password empty to use your SSH keys.
3. Choose a simulator. If it is off, it turns on.

| To | Do this |
| --- | --- |
| Touch | Use the left button |
| Pinch or turn with two fingers | Drag with the right button, or with Alt |
| Move two fingers together | The same with Shift |
| Type | Click the simulator and use the keyboard. Ctrl works as Command |
| Paste | Copy on this computer and press Ctrl+V in the simulator |
| Install an app | Use the button of the tab, or right-click an `.app` or `.ipa` in the explorer |

## Run your project

The play button of the list builds the open project on the Mac and opens it in the simulator. The button next
to it also updates the app whenever you save. It works with .NET MAUI, Flutter, React Native and Expo, and the
Mac needs their tools.
[More about it](https://github.com/wilsonvargas/remote-ios-simulator#running-your-project).

## Good to know

An app that you install has to be built for the simulator. Shortcuts that do not edit text, like Ctrl+Shift+P, still
work in Visual Studio Code. Closing the tab leaves the simulator on; the button in the list turns it
off.

The password is only saved if you ask for it, in the credential store of this computer.

## Work on it

```sh
cargo build -p rsim
cd vscode
npm ci
npm test
```

Open the `vscode` folder in Visual Studio Code, press F5, and set `remoteSimulator.programPath` to the
`rsim` you built. To make a package, put `rsim` and `rsim-agent-macos` in `vscode/bin` and run
`npm run package -- --target win32-x64`, or `linux-x64`.
