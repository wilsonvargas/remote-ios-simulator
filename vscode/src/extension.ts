import { accessSync, chmodSync, constants, existsSync } from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { Bridge } from './bridge';
import { chooseMac } from './chooser';
import { Devices } from './devices';
import { type Mac, describeMac } from './mac';
import type { Device, Notice, State } from './messages';
import { Panel } from './panel';

const MACS = 'macs';
const MAX_MACS = 5;

export function activate(context: vscode.ExtensionContext): void {
  const extension = new Extension(context);
  context.subscriptions.push(extension);
}

class Extension implements vscode.Disposable {
  private readonly bridge = new Bridge(() => this.program());
  private readonly panels = new Map<string, Panel>();
  private readonly subscriptions: vscode.Disposable[] = [this.bridge];
  /** The Mac it is connecting to or connected to, and the password that was typed for it. */
  private current: { mac: Mac; typed: string; remembered: boolean } | undefined;
  private last = this.bridge.state;
  /** The project that is running in a terminal. */
  private running: vscode.TaskExecution | undefined;

  constructor(private readonly context: vscode.ExtensionContext) {
    const devices = new Devices(this.bridge);
    const view = vscode.window.createTreeView('remoteSimulator.devices', {
      treeDataProvider: devices,
    });
    const commands: [string, (...given: never[]) => unknown][] = [
      ['connect', () => this.connect(false)],
      ['search', () => this.connect(true)],
      ['disconnect', () => this.disconnect()],
      ['forget', () => this.forget()],
      ['open', (device?: Device) => this.open(device)],
      ['shutDown', (device?: Device) => this.shutDown(device)],
      ['install', (device?: Device) => this.install(device)],
      ['run', (folder?: vscode.Uri) => this.run(false, folder)],
      ['runAndWatch', (folder?: vscode.Uri) => this.run(true, folder)],
      ['installFile', (file: vscode.Uri) => this.install(undefined, file)],
    ];
    for (const [name, run] of commands) {
      this.subscriptions.push(vscode.commands.registerCommand(`remoteSimulator.${name}`, run));
    }
    this.subscriptions.push(
      view,
      this.bridge.onState((state) => {
        const mac = state.link === 'online' && this.current;
        view.description = mac ? mac.mac.host : undefined;
        void this.react(state);
      }),
      this.bridge.onNotice((notice) => this.tell(notice)),
    );
  }

  private program() {
    const settings = vscode.workspace.getConfiguration('remoteSimulator');
    const chosen = settings.get('programPath', '').trim();
    const more = settings.get<string[]>('programArguments', []);
    if (chosen) return { path: chosen, arguments: more };
    const name = process.platform === 'win32' ? 'rsim.exe' : 'rsim';
    const included = path.join(this.context.extensionPath, 'bin', name);
    try {
      accessSync(included, constants.X_OK);
    } catch {
      try {
        // Installing the extension may lose it.
        chmodSync(included, 0o755);
      } catch {
        // Running it will tell why it does not work.
      }
    }
    return { path: included, arguments: more };
  }

  private get macs(): Mac[] {
    return this.context.globalState.get<Mac[]>(MACS, []);
  }

  private async connect(search: boolean): Promise<void> {
    const mac = await chooseMac(this.bridge, this.macs, search);
    if (!mac) return;
    const saved = await this.context.secrets.get(describeMac(mac));
    await this.login(mac, saved);
  }

  private async login(mac: Mac, saved?: string): Promise<void> {
    const typed =
      saved === undefined
        ? await vscode.window.showInputBox({
            title: `Password for ${describeMac(mac)}`,
            prompt: 'Leave it empty to use the SSH keys of this computer.',
            password: true,
            ignoreFocusOut: true,
          })
        : '';
    if (typed === undefined) return;
    this.current = { mac, typed, remembered: false };
    this.bridge.send({ connect: { ...mac, password: saved ?? typed } });
    await vscode.commands.executeCommand('remoteSimulator.devices.focus');
  }

  private disconnect(): void {
    this.current = undefined;
    this.bridge.send('disconnect');
  }

  private async forget(): Promise<void> {
    const macs = this.macs;
    const chosen = await vscode.window.showQuickPick(macs.map(describeMac), {
      title: 'Forget a Mac and its password',
      placeHolder: macs.length > 0 ? undefined : 'There are none',
    });
    if (!chosen) return;
    await this.context.secrets.delete(chosen);
    const left = this.macs.filter((mac) => describeMac(mac) !== chosen);
    await this.context.globalState.update(MACS, left);
  }

  /** Handles what changed in the connection. */
  private async react(state: State): Promise<void> {
    const last = this.last;
    this.last = state;
    const context = (name: string, value: unknown) =>
      vscode.commands.executeCommand('setContext', `remoteSimulator.${name}`, value);
    // Until there is a list, it looks as if it were still connecting.
    const isWaiting = state.link === 'online' && !state.devices;
    void context('link', state.again ? 'online' : isWaiting ? 'connecting' : state.link);
    void context('listed', state.devices !== null);

    if (state.fingerprint && state.fingerprint !== last.fingerprint) {
      await this.askTrust(state.fingerprint);
    } else if (state.link === 'offline' && last.link !== 'offline' && state.error) {
      await this.explain(state.error);
    } else if (state.devices && this.current && !this.current.remembered) {
      this.current.remembered = true;
      await this.remember(this.current.mac, this.current.typed);
    }
  }

  private async askTrust(fingerprint: string): Promise<void> {
    const host = this.current?.mac.host ?? 'this Mac';
    const answer = await vscode.window.showWarningMessage(
      `Is this your Mac?`,
      {
        modal: true,
        detail:
          `This computer has not connected to ${host} before. Its identity is:\n\n${fingerprint}` +
          '\n\nTo compare it, run this on the Mac:\nssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub',
      },
      'Trust',
    );
    // Meanwhile it may have stopped waiting for this answer.
    if (this.bridge.state.fingerprint === fingerprint) {
      this.bridge.send({ answer: answer === 'Trust' });
    }
  }

  private async explain(error: string): Promise<void> {
    const failed = this.current;
    this.current = undefined;
    if (!failed) return;
    const again = 'Try Again';
    const password = 'Enter Password';
    const answer = await vscode.window.showErrorMessage(error, again, password);
    if (answer === again) {
      const saved = await this.context.secrets.get(describeMac(failed.mac));
      await this.login(failed.mac, saved ?? failed.typed);
    } else if (answer === password) {
      await this.login(failed.mac);
    }
  }

  /** Remembers a Mac that works, and offers to do so with its password. */
  private async remember(mac: Mac, typed: string): Promise<void> {
    const name = describeMac(mac);
    const others = this.macs.filter((other) => describeMac(other) !== name);
    await this.context.globalState.update(MACS, [mac, ...others].slice(0, MAX_MACS));
    if (!typed || (await this.context.secrets.get(name)) === typed) return;
    const answer = await vscode.window.showInformationMessage(
      `Remember the password of ${name}? It is saved in the credential store of this computer.`,
      'Remember',
    );
    if (answer) await this.context.secrets.store(name, typed);
  }

  private tell({ udid, kind, text }: Notice): void {
    const panel = udid ? this.panels.get(udid) : undefined;
    if (kind === 'saved') {
      void vscode.window.showInformationMessage(`Saved ${text}`, 'Show').then((answer) => {
        if (!answer) return;
        void vscode.commands.executeCommand('revealFileInOS', vscode.Uri.file(text));
      });
    } else if (panel) {
      panel.tell(kind === 'installed' ? `${text} was installed` : text);
    } else if (kind === 'problem') {
      void vscode.window.showErrorMessage(text);
    }
  }

  private async pick(title: string, which: (device: Device) => boolean) {
    const devices = (this.bridge.state.devices ?? []).filter(which);
    const items = devices.map((device) => ({
      label: device.name,
      description: device.runtime,
      detail: device.booted ? 'On' : undefined,
      device,
    }));
    if (items.length === 0) {
      const text = this.bridge.state.devices
        ? 'There is no simulator to do that with'
        : 'Connect to a Mac first';
      void vscode.window.showInformationMessage(text);
      return undefined;
    }
    return (await vscode.window.showQuickPick(items, { title }))?.device;
  }

  private async open(given?: Device): Promise<void> {
    const device = given ?? (await this.pick('Open a simulator', () => true));
    if (!device) return;
    const shown = this.panels.get(device.udid);
    if (shown) {
      shown.reveal();
      return;
    }
    const panel = new Panel(this.bridge, device, this.context.extensionUri);
    this.panels.set(device.udid, panel);
    panel.onClosed(() => this.panels.delete(device.udid));
  }

  private async shutDown(given?: Device): Promise<void> {
    const device = given ?? (await this.pick('Turn off a simulator', ({ booted }) => booted));
    if (!device) return;
    this.panels.get(device.udid)?.dispose();
    this.bridge.send({ shut_down: device.udid });
  }

  /** Builds a project on the Mac and opens it in a simulator. */
  private async run(watch: boolean, given?: vscode.Uri): Promise<void> {
    if (!this.current || this.bridge.state.link !== 'online') {
      void vscode.window.showInformationMessage('Connect to a Mac first');
      return;
    }
    if (!vscode.workspace.isTrusted) {
      void vscode.window.showInformationMessage('Trust this folder first, because its code will run');
      return;
    }
    const { mac, typed } = this.current;
    const folder = await this.chooseProject(given);
    const device = folder && (await this.chooseTarget());
    if (!folder || !device) return;
    await this.open(device);
    await vscode.workspace.saveAll(false);
    const more = vscode.workspace
      .getConfiguration('remoteSimulator', folder)
      .get<string[]>('runArguments', []);
    const options = [folder.fsPath, '--mac', describeMac(mac), '--simulator', device.udid];
    if (watch) options.push('--watch');
    const { path: program } = this.program();
    // In Windows, terminals do not wait for the other one.
    const forTerminals = program.replace(/\.exe$/i, '.com');
    const task = new vscode.Task(
      { type: 'remoteSimulator' },
      vscode.TaskScope.Workspace,
      `Run ${path.basename(folder.fsPath)}`,
      'iOS Simulator',
      new vscode.ProcessExecution(
        existsSync(forTerminals) ? forTerminals : program,
        ['run', ...options, ...more],
        // Unlike the arguments, other users of this computer cannot see it.
        { env: { RSIM_PASSWORD: typed || ((await this.context.secrets.get(describeMac(mac))) ?? '') } },
      ),
    );
    task.presentationOptions = {
      reveal: vscode.TaskRevealKind.Always,
      panel: vscode.TaskPanelKind.Dedicated,
      echo: false,
      clear: true,
    };
    this.running?.terminate();
    this.running = await vscode.tasks.executeTask(task);
  }

  private async chooseProject(given?: vscode.Uri): Promise<vscode.Uri | undefined> {
    if (given) return given;
    const file = vscode.window.activeTextEditor?.document.uri;
    const active = file && vscode.workspace.getWorkspaceFolder(file);
    const folders = vscode.workspace.workspaceFolders ?? [];
    if (folders.length === 0) {
      void vscode.window.showInformationMessage('Open the folder of the project first');
      return undefined;
    }
    if (active || folders.length === 1) return (active ?? folders[0]).uri;
    return (await vscode.window.showWorkspaceFolderPick())?.uri;
  }

  /** The simulator in use, or the one that the user chooses. */
  private async chooseTarget(): Promise<Device | undefined> {
    const shown = [...this.panels.values()];
    const active = shown.find((panel) => panel.isActive);
    const only = active ?? (shown.length === 1 ? shown[0] : undefined);
    return only?.device ?? (await this.pick('Run in', () => true));
  }

  private async install(given?: Device, file?: vscode.Uri): Promise<void> {
    const shown = [...this.panels.values()];
    const only = shown.find((panel) => panel.isActive) ?? (shown.length === 1 ? shown[0] : undefined);
    const isShown = ({ udid }: Device) => this.panels.has(udid);
    if (shown.length === 0) {
      void vscode.window.showInformationMessage('Open the simulator where to install the app first');
      return;
    }
    const device = given ?? only?.device ?? (await this.pick('Install in', isShown));
    const app = file ?? (device && (await this.chooseApp()));
    if (!device || !app) return;
    this.panels.get(device.udid)?.reveal();
    this.bridge.send({ install: [device.udid, app.fsPath] });
  }

  private async chooseApp(): Promise<vscode.Uri | undefined> {
    // In Windows and Linux an `.app` is a folder, and a dialog cannot offer both.
    const folder = 'An .app folder';
    const archive = 'A .zip, .tar.gz or .ipa file';
    const kind = await vscode.window.showQuickPick([folder, archive], {
      title: 'Install an app that was built for the simulator',
    });
    if (!kind) return undefined;
    const chosen = await vscode.window.showOpenDialog({
      canSelectFolders: kind === folder,
      canSelectFiles: kind === archive,
      openLabel: 'Install',
      filters: kind === archive ? { Apps: ['zip', 'ipa', 'tar', 'gz', 'tgz'] } : undefined,
    });
    return chosen?.[0];
  }

  dispose(): void {
    this.running?.terminate();
    for (const panel of [...this.panels.values()]) panel.dispose();
    for (const subscription of this.subscriptions.splice(0)) subscription.dispose();
  }
}
