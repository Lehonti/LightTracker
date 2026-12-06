import assert from 'node:assert/strict';
import { test } from 'node:test';
import { encoderOf } from '../../../../test/support/export.ts';
import { decode, probe } from '../../../../test/support/ffmpeg.ts';

test('the header carries the sizes and format of 16-bit stereo PCM', () => {
  const encoder = encoderOf('wav', 48000);
  try {
    const data = encoder.write(Float32Array.of(0, 0.5, -0.5), Float32Array.of(0, -0.25, 0.25));
    const { head, tail } = encoder.finish();
    assert.equal(data.length, 12);
    assert.equal(tail.length, 0);
    const view = new DataView(head.buffer, head.byteOffset, head.byteLength);
    const text = (at: number): string => String.fromCharCode(...head.subarray(at, at + 4));
    assert.deepEqual(
      [text(0), view.getUint32(4, true), text(8), text(12), view.getUint32(16, true), view.getUint16(20, true), view.getUint16(22, true)],
      ['RIFF', 36 + 12, 'WAVE', 'fmt ', 16, 1, 2],
    );
    assert.deepEqual(
      [view.getUint32(24, true), view.getUint32(28, true), view.getUint16(32, true), view.getUint16(34, true), text(36), view.getUint32(40, true)],
      [48000, 48000 * 4, 4, 16, 'data', 12],
    );
    const file = new Uint8Array([...head, ...data, ...tail]);
    const { codecName, channels, sampleRate } = probe(file, 'wav');
    assert.deepEqual({ codec: codecName, channels, sampleRate }, { codec: 'pcm_s16le', channels: 2, sampleRate: 48000 });
    const decoded = decode(file, 'wav', 's16');
    assert.deepEqual([decoded.left.length, decoded.right.length], [3, 3]);
  } finally {
    encoder.free();
  }
});

test('an empty stream is a valid file with no samples', () => {
  const encoder = encoderOf('wav', 44100);
  try {
    const { head, tail } = encoder.finish();
    const decoded = decode(new Uint8Array([...head, ...tail]), 'wav', 's16');
    assert.deepEqual([decoded.left.length, decoded.right.length], [0, 0]);
  } finally {
    encoder.free();
  }
});

test('misuse is a bug: unequal channels, a write after finish, a second finish, a bad rate', () => {
  const encoder = encoderOf('wav', 44100);
  assert.throws(() => encoder.write(new Float32Array(2), new Float32Array(3)), RangeError);
  encoder.finish();
  assert.throws(() => encoder.write(new Float32Array(1), new Float32Array(1)), /after it was finished/);
  assert.throws(() => encoder.finish(), /after it was finished/);
  encoder.free();
  encoder.free();
  for (const rate of [0, 44100.5, 2 ** 30]) assert.throws(() => encoderOf('wav', rate), RangeError, String(rate));
});
