import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PendingEngineQueue } from './pending-queue.ts';

test('PendingEngineQueue coalesces repeated seeks, transport toggles, modes, and mutes to bounded size', () => {
  const queue = new PendingEngineQueue();
  const firstBytes = new Uint8Array([1, 2, 3]);
  const secondBytes = new Uint8Array([4, 5, 6]);

  queue.push({ kind: 'load', id: 1, bytes: firstBytes, mode: 'pass', song: 0, playAs: 'tracker' });
  queue.push({ kind: 'seekTime', seconds: 5 });
  queue.push({ kind: 'mute', channel: 0, muted: true });
  queue.push({ kind: 'play' });

  queue.push({ kind: 'stereoSeparation', percent: 60 });
  queue.push({ kind: 'load', id: 2, bytes: secondBytes, mode: 'loop', song: 1, playAs: 'openmpt' });

  for (let i = 0; i < 500; i += 1) {
    queue.push({ kind: 'seekTime', seconds: i });
    queue.push({ kind: i % 2 === 0 ? 'play' : 'pause' });
    queue.push({ kind: 'mode', mode: i % 2 === 0 ? 'loop' : 'pass' });
    queue.push({ kind: 'mute', channel: i % 8, muted: i % 3 === 0 });
  }
  queue.push({ kind: 'mute', channel: -1, muted: true });
  queue.push({ kind: 'mute', channel: 999, muted: true });

  const drained = queue.drain();
  assert.ok(drained.length <= 16, `expected coalesced messages, got ${drained.length}`);
  assert.deepEqual(drained[0], { kind: 'stereoSeparation', percent: 60 });
  assert.deepEqual(drained[1], { kind: 'load', id: 2, bytes: secondBytes, mode: 'loop', song: 1, playAs: 'openmpt' });
  assert.deepEqual(drained[2], { kind: 'mode', mode: 'pass' });
  assert.deepEqual(drained.at(-2), { kind: 'seekTime', seconds: 499 });
  assert.deepEqual(drained.at(-1), { kind: 'pause' });
  assert.deepEqual(queue.drain(), [], 'drain empties the queue');
});
