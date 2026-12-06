import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import fc from 'fast-check';
import { decode } from '../../../../test/support/ffmpeg.ts';
import { encoderOf } from '../../../../test/support/export.ts';
import type { StreamEncoder } from './encoder.ts';

function encode(encoder: StreamEncoder, left: Float32Array, right: Float32Array, chunk: number): { file: Uint8Array; writes: Uint8Array[] } {
  const writes: Uint8Array[] = [];
  for (let from = 0; from < left.length; from += chunk) writes.push(encoder.write(left.subarray(from, from + chunk), right.subarray(from, from + chunk)));
  const { head, tail } = encoder.finish();
  encoder.free();
  writes.push(tail);
  return { file: Buffer.concat([head, ...writes]), writes };
}

function streamInfo(file: Uint8Array): Record<string, number | string> {
  assert.equal(String.fromCharCode(...file.subarray(0, 4)), 'fLaC');
  assert.deepEqual([...file.subarray(4, 8)], [0x80, 0, 0, 34], 'one metadata block, the last, STREAMINFO of 34 bytes');
  const info = new DataView(file.buffer, file.byteOffset + 8, 34);
  return {
    minBlock: info.getUint16(0),
    maxBlock: info.getUint16(2),
    minFrame: info.getUint8(4) * 65536 + info.getUint16(5),
    maxFrame: info.getUint8(7) * 65536 + info.getUint16(8),
    sampleRate: info.getUint32(10) >>> 12,
    channels: ((info.getUint8(12) >> 1) & 7) + 1,
    bits: (((info.getUint8(12) & 1) << 4) | (info.getUint8(13) >> 4)) + 1,
    totalFrames: (info.getUint8(13) & 0xf) * 2 ** 32 + info.getUint32(14),
    md5: Buffer.from(file.subarray(26, 42)).toString('hex'),
  };
}

function noise(frames: number, amplitude: number, seed: number): Float32Array {
  const [values] = fc.sample(fc.array(fc.noBias(fc.integer({ min: -32768, max: 32767 })), { minLength: frames, maxLength: frames }), { seed, numRuns: 1 });
  return Float32Array.from(values ?? [], (value) => (value / 32768) * amplitude);
}

test('every length decodes to exactly what the WAV encoder writes, with STREAMINFO to match', () => {
  for (const frames of [0, 1, 2, 15, 16, 17, 255, 256, 257, 1000, 4095, 4096, 4097, 8192 + 17]) {
    const left = noise(frames, 0.3, frames + 1);
    const right = Float32Array.from(left, (x, i) => 0.5 * x + 0.1 * Math.sin(i / 7));
    const flac = encode(encoderOf('flac', 44100), left, right, 4096);
    const wav = encode(encoderOf('wav', 44100), left, right, 4096).file;
    const samples = wav.subarray(44);
    // decode throws on any ffmpeg stderr (including frame CRC mismatches).
    assert.deepEqual(decode(flac.file, 'flac', 's16'), decode(wav, 'wav', 's16'), `${frames} frames`);
    const frameSizes = flac.writes.map((bytes) => bytes.length).filter((size) => size > 0);
    assert.deepEqual(streamInfo(flac.file), {
      minBlock: 4096,
      maxBlock: 4096,
      minFrame: frames === 0 ? 0 : Math.min(...frameSizes),
      maxFrame: frames === 0 ? 0 : Math.max(...frameSizes),
      sampleRate: 44100,
      channels: 2,
      bits: 16,
      totalFrames: frames,
      md5: createHash('md5').update(samples).digest('hex'),
    }, `${frames} frames`);
  }
});

test('sample rates with and without a code of their own decode at their rate', () => {
  const left = noise(3000, 0.2, 5);
  for (const rate of [8000, 11025, 44100, 48000, 96000, 192000, 22000, 100000, 705600]) {
    const file = encode(encoderOf('flac', rate), left, left, 4096).file;
    assert.equal(streamInfo(file)['sampleRate'], rate);
    const decoded = decode(file, 'flac', 's16');
    assert.deepEqual([decoded.left.length, decoded.right.length], [3000, 3000], `${rate} Hz`);
  }
});

type Kind = 'constant' | 'verbatim' | 'fixed' | 'lpc';
type Layout = 'independent' | 'leftSide' | 'sideRight' | 'midSide';

function firstFrame(file: Uint8Array): { layout: Layout; kind: Kind } {
  const at = 42;
  assert.deepEqual([file[at], file[at + 1]], [0xff, 0xf8], 'sync code, fixed block size');
  const sizeCode = (file[at + 2] ?? 0) >> 4;
  const layouts = { 0b0001: 'independent', 0b1000: 'leftSide', 0b1001: 'sideRight', 0b1010: 'midSide' } as const;
  const assignment = (file[at + 3] ?? 0) >> 4;
  const layout = assignment === 0b0001 || assignment === 0b1000 || assignment === 0b1001 || assignment === 0b1010 ? layouts[assignment] : undefined;
  assert.ok(layout !== undefined, `channel assignment ${assignment}`);
  assert.equal(file[at + 4], 0, 'frame number 0');
  const subframe = at + 5 + (sizeCode === 0b0110 ? 1 : sizeCode === 0b0111 ? 2 : 0) + 1; // + CRC-8
  const type = ((file[subframe] ?? 0) >> 1) & 0x3f;
  const kind: Kind | undefined = type === 0 ? 'constant' : type === 1 ? 'verbatim' : type >= 8 && type <= 12 ? 'fixed' : type >= 32 ? 'lpc' : undefined;
  assert.ok(kind !== undefined, `subframe type ${type}`);
  return { layout, kind };
}

test('each block takes the coding its content calls for', () => {
  const silence = new Float32Array(1000);
  const sine = Float32Array.from({ length: 4096 }, (_, i) => 0.5 * Math.sin((2 * Math.PI * 440 * i) / 44100));
  const ramp = Float32Array.from({ length: 40 }, (_, i) => i / 40000);
  const square = Float32Array.from({ length: 4096 }, (_, i) => (Math.floor(i / 50) % 2 === 0 ? 1 : -1));
  const flac = (left: Float32Array, right: Float32Array): { layout: Layout; kind: Kind } =>
    firstFrame(encode(encoderOf('flac', 44100), left, right, 4096).file);
  assert.deepEqual(flac(silence, silence), { layout: 'independent', kind: 'constant' });
  assert.deepEqual(flac(noise(4096, 1, 9), noise(4096, 1, 10)), { layout: 'independent', kind: 'verbatim' });
  assert.deepEqual(flac(sine, new Float32Array(4096)), { layout: 'independent', kind: 'lpc' });
  assert.equal(flac(ramp, ramp).kind, 'fixed');
  assert.notEqual(flac(square, square).layout, 'independent', 'identical full-scale squares differ only by dither: a side layout');
});

test('misuse is a bug: unequal channels, a write after finish, a second finish, a bad rate', () => {
  const encoder = encoderOf('flac', 44100);
  assert.throws(() => encoder.write(new Float32Array(2), new Float32Array(3)), RangeError);
  encoder.finish();
  assert.throws(() => encoder.write(new Float32Array(1), new Float32Array(1)), /after it was finished/);
  assert.throws(() => encoder.finish(), /after it was finished/);
  encoder.free();
  encoder.free();
  for (const rate of [0, 44100.5, 2 ** 20]) assert.throws(() => encoderOf('flac', rate), RangeError, String(rate));
});
