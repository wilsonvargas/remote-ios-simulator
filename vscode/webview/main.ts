import {
  type Orientation, type Point, type Second, PASTE, fingers, isLandscape, pressed, secondFinger,
  toScreen, turned, usageOf,
} from './input.js';
import { Video } from './video.js';

declare function acquireVsCodeApi(): { postMessage(message: unknown): void };

type Heard =
  | { kind: 'video'; data: Uint8Array<ArrayBuffer> }
  | { kind: 'tell'; text: string }
  | {
      kind: 'state';
      link: 'offline' | 'connecting' | 'online';
      again: boolean;
      phase: 'booting' | 'streaming' | 'failed';
      error: string | null;
      installing: string | null;
    };
type State = Extract<Heard, { kind: 'state' }>;

const MAX_RESTARTS = 3;

const vscode = acquireVsCodeApi();
const element = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const [space, body, status, text, again, toast] = [
  'space', 'body', 'status', 'text', 'again', 'toast',
].map((id) => element(id));
const screen = element<HTMLCanvasElement>('screen');
const dots = [...document.querySelectorAll<HTMLElement>('.finger')];
const picture = screen.getContext('2d', { alpha: false })!;

let state: State | undefined;
let usable = false;
let orientation: Orientation = 'portrait';
/** Whether there is a picture of this simulator, even if it is an old one. */
let painted = false;
let restarts = 0;
let touch: { button: number; at: Point; second: Second } | undefined;
const held = new Set<number>();

const send = (message: unknown) => vscode.postMessage({ kind: 'send', message });

const video = new Video(
  (frame) => {
    if (screen.width !== frame.displayWidth || screen.height !== frame.displayHeight) {
      screen.width = frame.displayWidth;
      screen.height = frame.displayHeight;
    }
    picture.drawImage(frame, 0, 0);
    restarts = 0;
    if (!painted) {
      painted = true;
      place();
      update();
    }
  },
  (error) => {
    if (restarts++ < MAX_RESTARTS) vscode.postMessage({ kind: 'restart' });
    else tell(`The video cannot be shown: ${error}`);
  },
);

/** Puts the device in the middle of the tab, as large as possible. */
function place(): void {
  if (!painted) return;
  const [width, height] = [screen.width, screen.height];
  const short = Math.min(width, height);
  const ratio = Math.max(width, height) / short;
  // Phones without a home button, with it, and tablets.
  const [bezel, radius] = ratio > 1.9 ? [0.028, 0.135] : ratio > 1.6 ? [0.04, 0.01] : [0.028, 0.03];
  const edge = 2 * bezel * short;
  const [seenWidth, seenHeight] = isLandscape(orientation) ? [height, width] : [width, height];
  const scale = Math.min(
    (space.clientWidth - 24) / (seenWidth + edge),
    (space.clientHeight - 24) / (seenHeight + edge),
  );
  if (scale <= 0) return;
  body.style.width = `${(seenWidth + edge) * scale}px`;
  body.style.height = `${(seenHeight + edge) * scale}px`;
  body.style.borderRadius = `${(radius + bezel) * short * scale}px`;
  screen.style.width = `${width * scale}px`;
  screen.style.height = `${height * scale}px`;
  screen.style.borderRadius = `${radius * short * scale}px`;
  const angle = { portrait: 0, landscape_left: -90, upside_down: 180, landscape_right: 90 };
  screen.style.transform = `translate(-50%, -50%) rotate(${angle[orientation]}deg)`;
}

function turn(quarters: 1 | -1): void {
  lift();
  orientation = turned(orientation, quarters);
  send({ rotate: orientation });
  place();
  screen.focus();
}

/** Shows what is happening over the last picture. */
function update(): void {
  if (!state) return;
  const { link, phase, error, installing } = state;
  const wasUsable = usable;
  usable = link === 'online' && phase === 'streaming' && painted;
  if (wasUsable && !usable) release();
  // It may have been turned off meanwhile, and then it starts in the usual position.
  if (!wasUsable && usable && orientation !== 'portrait') send({ rotate: orientation });

  const shown =
    link === 'offline' ? 'Not connected to a Mac'
    : link === 'connecting' ? (state.again ? 'The connection was lost. Reconnecting…' : 'Connecting…')
    : phase === 'booting' ? 'Turning on…'
    : phase === 'failed' ? (error ?? 'The simulator is not working')
    : painted ? ''
    : 'Waiting for the screen…';
  text.textContent = shown;
  status.hidden = shown === '';
  again.hidden = link !== 'offline' && !(link === 'online' && phase === 'failed');
  again.textContent = link === 'offline' ? 'Connect' : 'Try Again';
  body.hidden = !painted;
  body.classList.toggle('old', !usable);
  for (const id of ['left', 'right', 'home', 'screenshot']) {
    element<HTMLButtonElement>(id).disabled = !usable;
  }
  const install = element<HTMLButtonElement>('install');
  install.disabled = !usable || installing !== null;
  install.classList.toggle('busy', installing !== null);
  install.title = installing ? `Installing ${installing}…` : 'Install an app';
}

let hiding: number | undefined;
function tell(what: string): void {
  toast.textContent = what;
  toast.hidden = false;
  clearTimeout(hiding);
  hiding = setTimeout(() => (toast.hidden = true), 5000);
}

window.addEventListener('message', ({ data: heard }: MessageEvent<Heard>) => {
  if (heard.kind === 'video') {
    video.decode(heard.data);
  } else if (heard.kind === 'tell') {
    tell(heard.text);
  } else {
    state = heard;
    update();
  }
});

/** The position within the screen as it is seen, or the closest one if it is outside. */
function locate(event: PointerEvent): Point {
  const seen = screen.getBoundingClientRect();
  const ratio = (value: number) => Math.min(Math.max(value, 0), 1);
  return {
    x: ratio((event.clientX - seen.left) / seen.width),
    y: ratio((event.clientY - seen.top) / seen.height),
  };
}

function sendTouch(phase: 'began' | 'moved' | 'ended'): void {
  if (!touch) return;
  const seen = screen.getBoundingClientRect();
  const down = fingers(touch.at, touch.second, seen.width, seen.height);
  const [at, second] = down.map((point) => {
    const { x, y } = toScreen(orientation, point);
    return [x, y];
  });
  send({ touch: { phase, at, second: second ?? null } });
  const outside = body.getBoundingClientRect();
  dots.forEach((dot, i) => {
    dot.hidden = down.length < 2 || phase === 'ended';
    if (dot.hidden) return;
    dot.style.left = `${seen.left - outside.left + down[i].x * seen.width}px`;
    dot.style.top = `${seen.top - outside.top + down[i].y * seen.height}px`;
  });
}

function lift(): void {
  sendTouch('ended');
  touch = undefined;
}

screen.addEventListener('pointerdown', (event) => {
  screen.focus();
  const second = secondFinger(event.button, event.altKey, event.shiftKey);
  if (!usable || touch || second === undefined) return;
  screen.setPointerCapture(event.pointerId);
  touch = { button: event.button, at: locate(event), second };
  sendTouch('began');
});
screen.addEventListener('pointermove', (event) => {
  if (!touch) return;
  // Another button that is released while one stays down arrives as a movement.
  const mask = touch.button === 0 ? 1 : 2;
  if (event.pointerType === 'mouse' && !(event.buttons & mask)) return lift();
  const at = locate(event);
  if (at.x === touch.at.x && at.y === touch.at.y) return;
  touch.at = at;
  sendTouch('moved');
});
screen.addEventListener('pointerup', (event) => {
  if (!touch || event.button !== touch.button) return;
  touch.at = locate(event);
  lift();
});
screen.addEventListener('lostpointercapture', lift);
// Visual Studio Code would open its own menu, which takes the next click.
document.addEventListener(
  'contextmenu',
  (event) => {
    event.preventDefault();
    event.stopImmediatePropagation();
  },
  true,
);

screen.addEventListener('keydown', (event) => {
  const usage = usable ? pressed(event) : undefined;
  if (usage === undefined) return;
  // Visual Studio Code listens further out, and would also react to it.
  event.preventDefault();
  event.stopPropagation();
  // The simulator repeats the keys that stay down by itself.
  if (event.repeat || held.has(usage)) return;
  held.add(usage);
  const message = { key: { usage, pressed: true } };
  if (usage === PASTE && event.ctrlKey) vscode.postMessage({ kind: 'paste', message });
  else send(message);
});
window.addEventListener('keyup', ({ code }) => {
  const usage = usageOf(code);
  if (usage !== undefined && held.delete(usage)) send({ key: { usage, pressed: false } });
});

/** The releases will not arrive if the tab is not active. */
function release(): void {
  lift();
  for (const usage of held) send({ key: { usage, pressed: false } });
  held.clear();
}
screen.addEventListener('blur', release);
window.addEventListener('blur', release);
window.addEventListener('focus', () => vscode.postMessage({ kind: 'focus' }));

element('left').addEventListener('click', () => turn(1));
element('right').addEventListener('click', () => turn(-1));
for (const id of ['home', 'screenshot']) {
  element(id).addEventListener('click', () => {
    send(id);
    screen.focus();
  });
}
element('install').addEventListener('click', () => vscode.postMessage({ kind: 'install' }));
again.addEventListener('click', () => {
  vscode.postMessage({ kind: state?.link === 'offline' ? 'connect' : 'retry' });
});
new ResizeObserver(place).observe(space);
vscode.postMessage({ kind: 'ready' });
