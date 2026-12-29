import assert from 'node:assert/strict';
import { test } from 'node:test';
// These run compiled, next to the folders of what they test.
import { describeHost, describeMac, parseMac } from '../src/mac.js';
import { Reader } from '../src/messages.js';
import { fingers, pressed, secondFinger, toScreen, turned } from '../webview/input.js';
import { inspect } from '../webview/video.js';

test('messages are read whatever the size of the pieces', () => {
  const message = (tag: number, payload: Buffer) => {
    const head = Buffer.alloc(5);
    head.writeUInt32LE(payload.length + 1);
    head[4] = tag;
    return Buffer.concat([head, payload]);
  };
  const video = Buffer.concat([Buffer.from([2]), Buffer.from('ID'), Buffer.from([0, 0, 1, 9])]);
  const notice = { udid: null, kind: 'problem', text: 'ñ' };
  const all = Buffer.concat([
    message(3, video),
    message(9, Buffer.from('from the future')),
    message(2, Buffer.from(JSON.stringify(notice))),
  ]);
  const expected = [
    { kind: 'video', udid: 'ID', data: new Uint8Array([0, 0, 1, 9]) },
    { kind: 'notice', notice },
  ];
  for (const size of [1, 3, 7, all.length]) {
    const reader = new Reader();
    const read = [];
    for (let i = 0; i < all.length; i += size) read.push(...reader.read(all.subarray(i, i + size)));
    assert.deepEqual(read, expected);
  }
});

test('a mac is written as user@host', () => {
  assert.deepEqual(parseMac(' ana@mac.local '), { user: 'ana', host: 'mac.local', port: 22 });
  for (const text of ['ana@10.0.0.2:2222', 'ana@mac', 'ana@[::1]', 'ana@[::1]:2222']) {
    assert.equal(describeMac(parseMac(text)!), text);
  }
  for (const text of ['', 'mac', '@mac', 'ana@', 'ana@mac:0', 'ana@mac:99999', 'ana@a b']) {
    assert.equal(parseMac(text), undefined, text);
  }
});

test('a computer without a name says what it looks like', () => {
  const host = { address: '10.0.0.2', name: null, likely_mac: true };
  assert.equal(describeHost(host), 'Probably a Mac');
  assert.equal(describeHost({ ...host, likely_mac: false }), 'Other computer');
  assert.equal(describeHost({ ...host, name: 'mini' }), 'mini');
});

test('touches turn with the device', () => {
  const at = { x: 0.1, y: 0.2 };
  assert.deepEqual(toScreen('landscape_left', at), { x: 0.8, y: 0.1 });
  assert.deepEqual(toScreen('landscape_right', at), { x: 0.2, y: 0.9 });
  assert.equal(turned('portrait', 1), 'landscape_left');
  assert.equal(turned('portrait', -1), 'landscape_right');
});

test('the right button and alt use two fingers', () => {
  assert.equal(secondFinger(0, false, true), 'none');
  assert.equal(secondFinger(0, true, false), 'opposite');
  assert.equal(secondFinger(2, false, true), 'beside');
  assert.equal(secondFinger(1, false, false), undefined);
  assert.deepEqual(fingers({ x: 0.25, y: 1 }, 'opposite', 100, 200)[1], { x: 0.75, y: 0 });
  assert.deepEqual(fingers({ x: 1, y: 0.5 }, 'beside', 200, 100), [
    { x: 0.9, y: 0.5 },
    { x: 1, y: 0.5 },
  ]);
});

test('shortcuts to edit go to the simulator and the others to the editor', () => {
  const press = (code: string, ...held: string[]) =>
    pressed({
      code,
      ctrlKey: held.includes('ctrl'),
      shiftKey: held.includes('shift'),
      altKey: held.includes('alt'),
    });
  assert.equal(press('KeyA'), 0x04);
  assert.equal(press('Digit0'), 0x27);
  assert.equal(press('CapsLock'), 0x39);
  assert.equal(press('ArrowUp'), 0x52);
  assert.equal(press('NumpadAdd'), 0x57);
  assert.equal(press('IntlBackslash'), 0x64);
  assert.equal(press('KeyV', 'ctrl'), 0x19);
  assert.equal(press('KeyZ', 'ctrl', 'shift'), 0x1d);
  assert.equal(press('Digit2', 'ctrl', 'alt'), 0x1f);
  for (const key of ['F1', 'MetaLeft']) assert.equal(press(key), undefined);
  assert.equal(press('KeyP', 'ctrl'), undefined);
  assert.equal(press('KeyC', 'ctrl', 'shift'), undefined);
});

test('the video says when it can start and its codec', () => {
  const start = [0, 0, 0, 1];
  const parameters = [...start, 0x67, 0x42, 0xc0, 0x1f, 9, ...start, 0x68, 1, 2];
  assert.deepEqual(inspect(new Uint8Array([...parameters, 0, 0, 1, 0x65, 7])), {
    key: true,
    codec: 'avc1.42c01f',
  });
  assert.equal(inspect(new Uint8Array([...start, 0x41, 7])).key, false);
});
