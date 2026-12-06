import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { decode, probe } from '../../../../test/support/ffmpeg.ts';
import { createVorbisEncoder } from './vorbis.ts';

const wasm = (name: string): WebAssembly.Module =>
  new WebAssembly.Module(readFileSync(new URL(`../../../../node_modules/wasm-media-encoders/wasm/${name}`, import.meta.url)));
const ogg = wasm('ogg.wasm');

test('a module built for another format is refused at creation', () => {
  // mp3.wasm shares exports and version with ogg.wasm; only its MIME type differs.
  assert.throws(() => createVorbisEncoder(wasm('mp3.wasm'), 44100), /for audio\/mpeg/);
});

test('a rate libvorbis has no setup for is refused at creation', () => {
  assert.throws(() => createVorbisEncoder(ogg, 384000), /no setup for 384000 Hz/);
  assert.throws(() => createVorbisEncoder(ogg, 0), RangeError);
});

test('an empty stream is a valid Ogg Vorbis file with no samples', () => {
  const encoder = createVorbisEncoder(ogg, 44100);
  const { head, tail } = encoder.finish();
  encoder.free();
  const file = new Uint8Array([...head, ...tail]);
  const { codecName, channels, sampleRate } = probe(file, 'ogg');
  assert.deepEqual({ codec: codecName, channels, sampleRate }, { codec: 'vorbis', channels: 2, sampleRate: 44100 });
  const decoded = decode(file, 'ogg', 'f32');
  assert.deepEqual([decoded.left.length, decoded.right.length], [0, 0]);
});

test('misuse is a bug, and a refused write changes nothing', () => {
  const encoder = createVorbisEncoder(ogg, 48000);
  assert.throws(() => encoder.write(new Float32Array(2), new Float32Array(3)), RangeError);
  assert.throws(() => encoder.write(Float32Array.of(0, Number.NaN), new Float32Array(2)), /frame 1 is not finite/);
  const reference = createVorbisEncoder(ogg, 48000);
  const tone = Float32Array.from({ length: 5000 }, (_, i) => 0.25 * Math.sin(i / 10));
  const bytes = (stream: typeof encoder): Uint8Array => {
    const body = stream.write(tone, tone);
    const { head, tail } = stream.finish();
    return new Uint8Array([...head, ...body, ...tail]);
  };
  assert.deepEqual(bytes(encoder), bytes(reference));
  assert.throws(() => encoder.write(new Float32Array(1), new Float32Array(1)), /after it was finished/);
  assert.throws(() => encoder.finish(), /after it was finished/);
  encoder.free();
  encoder.free();
  reference.free();
  assert.throws(() => encoder.write(new Float32Array(1), new Float32Array(1)), /after it was freed/);
});
