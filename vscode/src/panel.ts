import { randomBytes } from 'node:crypto';
import * as vscode from 'vscode';
import type { Bridge } from './bridge';
import type { Device, State } from './messages';

/** A larger text would hold back the touches and the keys for too long. */
const MAX_TEXT = 1024 * 1024;

/** What the tab says. See `webview/main.ts`. */
type Said =
  | { kind: 'ready' | 'restart' | 'retry' | 'install' | 'focus' | 'connect' }
  | { kind: 'send'; message: unknown }
  /** A key that may paste, so the text has to be there before. */
  | { kind: 'paste'; message: unknown };

/** The tab of a simulator. */
export class Panel implements vscode.Disposable {
  private readonly panel: vscode.WebviewPanel;
  private readonly subscriptions: vscode.Disposable[] = [];
  private readonly closing = new vscode.EventEmitter<void>();
  readonly onClosed = this.closing.event;
  private ready = false;
  /** Whether it asked for the simulator, and does not know yet what happened. */
  private asked = false;
  /** The last text that was sent. The simulator may have copied something else after it. */
  private copied: string | undefined;
  /** Keeps the order of what is sent while the clipboard is being read. */
  private queue = Promise.resolve();

  constructor(
    private readonly bridge: Bridge,
    readonly device: Device,
    extension: vscode.Uri,
  ) {
    const folders = ['media', 'out/webview'].map((name) => vscode.Uri.joinPath(extension, name));
    this.panel = vscode.window.createWebviewPanel(
      'remoteSimulator.simulator',
      device.name,
      vscode.ViewColumn.Beside,
      // Without it, the video would start again each time the tab is shown.
      { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: folders },
    );
    this.panel.iconPath = vscode.Uri.joinPath(extension, 'media', 'icon.png');
    this.subscriptions.push(
      this.panel.webview.onDidReceiveMessage((said: Said) => this.hear(said)),
      this.panel.onDidDispose(() => this.dispose()),
      bridge.onState((state) => this.show(state)),
      bridge.onVideo(({ udid, data }) => {
        if (udid === device.udid) void this.panel.webview.postMessage({ kind: 'video', data });
      }),
    );
    this.panel.webview.html = html(this.panel.webview, folders[0], folders[1]);
  }

  get isActive(): boolean {
    return this.panel.active;
  }

  reveal(): void {
    this.panel.reveal();
  }

  tell(text: string): void {
    void this.panel.webview.postMessage({ kind: 'tell', text });
  }

  private hear(said: Said): void {
    const { udid } = this.device;
    switch (said.kind) {
      case 'ready':
        // It is loaded again when it moves to another window, and then it needs a whole picture.
        if (this.isOpen()) this.bridge.send({ restart: udid });
        this.ready = true;
        this.show(this.bridge.state);
        break;
      case 'restart':
        this.bridge.send({ restart: udid });
        break;
      case 'retry':
        this.bridge.send({ retry: udid });
        break;
      case 'install':
        void vscode.commands.executeCommand('remoteSimulator.install', this.device);
        break;
      case 'connect':
        void vscode.commands.executeCommand('remoteSimulator.connect');
        break;
      // Also for those who paste with the menus of iOS.
      case 'focus':
        this.enqueue(() => this.copy());
        break;
      case 'paste':
        this.enqueue(async () => {
          await this.copy();
          this.bridge.send({ send: [udid, said.message] });
        });
        break;
      case 'send':
        this.enqueue(() => this.bridge.send({ send: [udid, said.message] }));
        break;
    }
  }

  private enqueue(step: () => void | Promise<void>): void {
    this.queue = this.queue.then(step).catch((error) => this.tell(String(error)));
  }

  /** Takes the text that was copied on this computer to the simulator. */
  private async copy(): Promise<void> {
    if (!this.isStreaming()) return;
    const text = (await vscode.env.clipboard.readText()).replaceAll('\r\n', '\n');
    if (text === '' || text === this.copied) return;
    this.copied = text;
    if (Buffer.byteLength(text) > MAX_TEXT) {
      this.tell('The copied text is too long for the simulator');
    } else {
      this.bridge.send({ send: [this.device.udid, { clipboard: text }] });
    }
  }

  private find(state = this.bridge.state) {
    return state.open.find((open) => open.udid === this.device.udid);
  }

  private isOpen(): boolean {
    return this.find() !== undefined;
  }

  private isStreaming(): boolean {
    return this.bridge.state.link === 'online' && this.find()?.phase === 'streaming';
  }

  private show(state: State): void {
    if (!this.ready) return;
    const open = this.find(state);
    if (open || state.link !== 'online') this.asked = false;
    if (!this.isStreaming()) this.copied = undefined;
    if (!open && !this.asked && state.link === 'online' && state.devices) {
      this.asked = true;
      this.bridge.send({ open: this.device.udid });
    }
    void this.panel.webview.postMessage({
      kind: 'state',
      link: state.link,
      again: state.again,
      phase: open?.phase ?? 'booting',
      error: open?.error ?? null,
      installing: open?.installing ?? null,
    });
  }

  dispose(): void {
    if (this.isOpen()) this.bridge.send({ close: this.device.udid });
    for (const subscription of this.subscriptions.splice(0)) subscription.dispose();
    this.panel.dispose();
    this.closing.fire();
    this.closing.dispose();
  }
}

function html(webview: vscode.Webview, media: vscode.Uri, scripts: vscode.Uri): string {
  const nonce = randomBytes(16).toString('base64');
  const uri = (folder: vscode.Uri, name: string) =>
    webview.asWebviewUri(vscode.Uri.joinPath(folder, name));
  const button = (id: string, title: string, icon: string) =>
    `<button id="${id}" title="${title}" aria-label="${title}">
      <svg viewBox="0 0 24 24" aria-hidden="true">${icon}</svg></button>`;
  const turn = '<path d="M4 9h10a5.5 5.5 0 0 1 0 11H9"/><path d="M8 4.5 3.5 9 8 13.5"/>';
  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none';
    style-src ${webview.cspSource} 'unsafe-inline'; script-src ${webview.cspSource} 'nonce-${nonce}'">
  <link rel="stylesheet" href="${uri(media, 'simulator.css')}">
</head>
<body>
  <div id="toolbar" role="toolbar" aria-label="Simulator">
    ${button('install', 'Install an app', '<path d="M12 4v11"/><path d="M7.5 11 12 15.5 16.5 11"/><path d="M4 16v4h16v-4"/>')}
    ${button('left', 'Turn left', turn)}
    ${button('right', 'Turn right', `<g transform="matrix(-1 0 0 1 24 0)">${turn}</g>`)}
    ${button('home', 'Home', '<path d="M4 11 12 4l8 7"/><path d="M6 9.5V20h12V9.5"/>')}
    ${button('screenshot', 'Take a screenshot', '<path d="M4 8h4l1.5-2.5h5L16 8h4v11H4z"/><circle cx="12" cy="13" r="3.3"/>')}
  </div>
  <main id="space">
    <div id="body" hidden>
      <canvas id="screen" tabindex="0" role="application" aria-label="Screen of the simulator"></canvas>
      <i class="finger" hidden></i><i class="finger" hidden></i>
    </div>
    <div id="status" role="status"><p id="text"></p><button id="again" hidden></button></div>
    <p id="toast" role="status" hidden></p>
  </main>
  <script type="module" nonce="${nonce}" src="${uri(scripts, 'main.js')}"></script>
</body>
</html>`;
}
