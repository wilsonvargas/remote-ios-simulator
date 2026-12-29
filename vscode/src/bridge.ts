import { type ChildProcess, spawn } from 'node:child_process';
import * as vscode from 'vscode';
import { type Notice, OFFLINE, Reader, type State } from './messages';

/** Runs `rsim`, which connects to the Mac, and talks to it. */
export class Bridge implements vscode.Disposable {
  private child: ChildProcess | undefined;
  private readonly states = new vscode.EventEmitter<State>();
  private readonly notices = new vscode.EventEmitter<Notice>();
  private readonly videos = new vscode.EventEmitter<{ udid: string; data: Uint8Array }>();

  readonly onState = this.states.event;
  readonly onNotice = this.notices.event;
  readonly onVideo = this.videos.event;
  state: State = OFFLINE;

  constructor(private readonly program: () => { path: string; arguments: string[] }) {}

  /** Sends one of the commands in `crates/client/src/bridge.rs`. */
  send(command: object | string): void {
    const child = this.child ?? this.start();
    child.stdin?.write(`${JSON.stringify(command)}\n`);
  }

  private start(): ChildProcess {
    const { path, arguments: more } = this.program();
    const child = spawn(path, ['--bridge', ...more], { windowsHide: true });
    this.child = child;
    const reader = new Reader();
    let errors = '';
    child.stdout.on('data', (piece: Buffer) => {
      for (const message of reader.read(piece)) {
        if (this.child !== child) return;
        if (message.kind === 'state') this.update(message.state);
        else if (message.kind === 'notice') this.notices.fire(message.notice);
        else this.videos.fire(message);
      }
    });
    child.stderr.on('data', (piece: Buffer) => {
      errors = (errors + piece.toString()).slice(-2000);
    });
    // Writing to a program that ended fails, which `close` already tells.
    child.stdin.on('error', () => {});
    const ended = (error: string) => {
      if (this.child !== child) return;
      this.child = undefined;
      this.update({ ...OFFLINE, error });
    };
    child.on('error', (error) => ended(`Could not run ${path}: ${error.message}`));
    child.on('close', () => ended(errors.trim() || 'rsim ended unexpectedly'));
    return child;
  }

  private update(state: State): void {
    this.state = state;
    this.states.fire(state);
  }

  /** The program ends by itself when nobody can send it more commands. */
  dispose(): void {
    const child = this.child;
    this.child = undefined;
    child?.stdin?.end();
    this.states.dispose();
    this.notices.dispose();
    this.videos.dispose();
  }
}
