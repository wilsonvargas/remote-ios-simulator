/** What `rsim --bridge` writes. See `crates/client/src/bridge.rs`. */

import type { Host } from './mac';

export interface Device {
  udid: string;
  name: string;
  runtime: string;
  booted: boolean;
  task: 'booting' | 'shutting_down' | null;
}

export interface OpenSimulator {
  udid: string;
  phase: 'booting' | 'streaming' | 'failed';
  error: string | null;
  /** The app that is being installed. */
  installing: string | null;
}

export interface State {
  link: 'offline' | 'connecting' | 'online';
  error: string | null;
  /** The identity of a Mac that waits for an answer. */
  fingerprint: string | null;
  installing_agent: boolean;
  /** Whether it is recovering a connection that was lost. */
  again: boolean;
  devices: Device[] | null;
  open: OpenSimulator[];
  scan: Scan;
}

/** The search for Macs on the network. */
export interface Scan {
  /** How many there have been, to tell them apart. */
  count: number;
  running: boolean;
  hosts: Host[];
}

export interface Notice {
  udid: string | null;
  kind: 'saved' | 'installed' | 'problem';
  text: string;
}

export type Message =
  | { kind: 'state'; state: State }
  | { kind: 'notice'; notice: Notice }
  | { kind: 'video'; udid: string; data: Uint8Array };

export const OFFLINE: State = {
  link: 'offline',
  error: null,
  fingerprint: null,
  installing_agent: false,
  again: false,
  devices: null,
  open: [],
  scan: { count: 0, running: false, hosts: [] },
};

/** Puts together the messages, which arrive in pieces of any size. */
export class Reader {
  private pieces: Buffer[] = [];
  private length = 0;

  /** Returns the messages that `piece` completes. */
  read(piece: Buffer): Message[] {
    this.pieces.push(piece);
    this.length += piece.length;
    const messages: Message[] = [];
    for (;;) {
      const head = this.peek(4);
      if (!head) return messages;
      const size = 4 + head.readUInt32LE(0);
      const whole = this.peek(size);
      if (!whole) return messages;
      const rest = whole.subarray(size);
      this.pieces = rest.length > 0 ? [rest] : [];
      this.length = rest.length;
      const message = parse(whole[4], whole.subarray(5, size));
      if (message) messages.push(message);
    }
  }

  /** Everything that has arrived, if it is at least `size` bytes. */
  private peek(size: number): Buffer | undefined {
    if (this.length < size) return undefined;
    if (this.pieces.length > 1) this.pieces = [Buffer.concat(this.pieces, this.length)];
    return this.pieces[0];
  }
}

function parse(tag: number, payload: Buffer): Message | undefined {
  switch (tag) {
    case 1:
      return { kind: 'state', state: JSON.parse(payload.toString()) };
    case 2:
      return { kind: 'notice', notice: JSON.parse(payload.toString()) };
    case 3: {
      const start = 1 + payload[0];
      // A copy, because what is around it in memory must not go to the tab.
      const data = Uint8Array.from(payload.subarray(start));
      return { kind: 'video', udid: payload.toString('utf8', 1, start), data };
    }
    default:
      return undefined;
  }
}
