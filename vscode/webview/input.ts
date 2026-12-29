/** Turns the mouse and the keyboard into what the simulator understands. */

export interface Point {
  x: number;
  y: number;
}

export const ORIENTATIONS = ['portrait', 'landscape_left', 'upside_down', 'landscape_right'] as const;
export type Orientation = (typeof ORIENTATIONS)[number];

/** Turns the device a quarter, to the left with 1 and to the right with -1. */
export function turned(orientation: Orientation, quarters: 1 | -1): Orientation {
  return ORIENTATIONS[(ORIENTATIONS.indexOf(orientation) + quarters + 4) % 4];
}

export function isLandscape(orientation: Orientation): boolean {
  return orientation.startsWith('landscape');
}

/** Where a point of the device, as it is seen, is on its screen, which never turns. */
export function toScreen(orientation: Orientation, { x, y }: Point): Point {
  switch (orientation) {
    case 'portrait':
      return { x, y };
    case 'landscape_left':
      return { x: 1 - y, y: x };
    case 'upside_down':
      return { x: 1 - x, y: 1 - y };
    case 'landscape_right':
      return { x: y, y: 1 - x };
  }
}

/** How far apart two fingers that move together are, as a part of the shortest side. */
const APART = 0.2;

export type Second = 'none' | 'opposite' | 'beside';

/** The second finger that a mouse button moves, or nothing if it does not touch. */
export function secondFinger(button: number, alt: boolean, shift: boolean): Second | undefined {
  if (button === 0 && !alt) return 'none';
  if (button === 0 || button === 2) return shift ? 'beside' : 'opposite';
  return undefined;
}

/** Where the fingers are, on a screen seen with this size. */
export function fingers(at: Point, second: Second, width: number, height: number): Point[] {
  switch (second) {
    case 'none':
      return [at];
    case 'opposite':
      return [at, { x: 1 - at.x, y: 1 - at.y }];
    case 'beside': {
      const apart = (APART * Math.min(width, height)) / width;
      const x = Math.min(at.x, 1 - apart);
      return [{ x, y: at.y }, { x: x + apart, y: at.y }];
    }
  }
}

/** The keys in the keyboard page of the USB HID usage tables, by their position. */
const USAGES = new Map<string, number>([
  ...[...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'].map((key, i): [string, number] => [`Key${key}`, 0x04 + i]),
  ...[...'1234567890'].map((key, i): [string, number] => [`Digit${key}`, 0x1e + i]),
  ...[
    'Enter', 'Escape', 'Backspace', 'Tab', 'Space', 'Minus', 'Equal', 'BracketLeft',
    'BracketRight', 'Backslash', '', 'Semicolon', 'Quote', 'Backquote', 'Comma', 'Period', 'Slash',
    'CapsLock',
  ].map((key, i): [string, number] => [key, 0x28 + i]),
  ...[
    'Insert', 'Home', 'PageUp', 'Delete', 'End', 'PageDown', 'ArrowRight', 'ArrowLeft',
    'ArrowDown', 'ArrowUp',
  ].map((key, i): [string, number] => [key, 0x49 + i]),
  ...[
    'NumpadDivide', 'NumpadMultiply', 'NumpadSubtract', 'NumpadAdd', 'NumpadEnter', 'Numpad1',
    'Numpad2', 'Numpad3', 'Numpad4', 'Numpad5', 'Numpad6', 'Numpad7', 'Numpad8', 'Numpad9',
    'Numpad0', 'NumpadDecimal', 'IntlBackslash',
  ].map((key, i): [string, number] => [key, 0x54 + i]),
  ['ShiftLeft', 0xe1],
  ['AltLeft', 0xe2],
  ['ShiftRight', 0xe5],
  ['AltRight', 0xe6],
  // Shortcuts use Command on iOS, and the Windows key belongs to the system.
  ['ControlLeft', 0xe3],
  ['ControlRight', 0xe7],
]);
USAGES.delete('');

export const PASTE = 0x19;

/** The shortcuts to edit text go to the simulator, and the others to Visual Studio Code. */
const EDITING = new Set([
  'KeyA', 'KeyC', 'KeyV', 'KeyX', 'KeyZ', 'KeyB', 'KeyI', 'KeyU', 'Backspace', 'Delete',
  'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'ControlLeft', 'ControlRight', 'ShiftLeft',
  'ShiftRight',
]);

export interface KeyPress {
  code: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

/** The key to press in the simulator, or nothing if it is for Visual Studio Code. */
export function pressed({ code, ctrlKey, shiftKey, altKey }: KeyPress): number | undefined {
  // Ctrl with Alt is how some keyboards write symbols.
  if (ctrlKey && !altKey && !EDITING.has(code)) return undefined;
  if (ctrlKey && !altKey && shiftKey && /^Key[^Z]$/.test(code)) return undefined;
  return USAGES.get(code);
}

export function usageOf(code: string): number | undefined {
  return USAGES.get(code);
}
