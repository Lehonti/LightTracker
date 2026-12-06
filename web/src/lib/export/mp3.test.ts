import assert from 'node:assert/strict';
import { test } from 'node:test';
import { encoderOf } from '../../../../test/support/export.ts';
import { showcaseAudio as music } from '../../../../test/support/fixtures.ts';
import { SHOWCASE_XM } from '../../../../test/support/showcase-modules.ts';
import type { StereoPcm } from '../../../../test/support/ffmpeg.ts';
import { alignmentLag, decode, encodeLame, probe, snrDb } from '../../../../test/support/ffmpeg.ts';

type Mp3SampleRate = 32000 | 44100 | 48000;

const MINUS_6_DBFS = 10 ** (-6 / 20);
const MAX_LAG = 4000;

function signal(seconds: number, sampleRate: number, sample: (n: number, channel: 0 | 1) => number): StereoPcm {
  const frames = Math.round(seconds * sampleRate);
  return {
    left: Float32Array.from({ length: frames }, (_, n) => sample(n, 0)),
    right: Float32Array.from({ length: frames }, (_, n) => sample(n, 1)),
  };
}

function sine(frequency: number, sampleRate: number): StereoPcm {
  return signal(5, sampleRate, (n) => MINUS_6_DBFS * Math.sin((2 * Math.PI * frequency * n) / sampleRate));
}

function noise(seed: number, sampleRate: number): StereoPcm {
  let state = seed >>> 0;
  const next = (): number => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    return state >>> 0;
  };
  return signal(5, sampleRate, () => MINUS_6_DBFS * (2 * (next() / 2 ** 32) - 1));
}

function sweep(sampleRate: number): StereoPcm {
  const seconds = 5;
  const rate = Math.log(20000 / 20);
  return signal(seconds, sampleRate, (n) => {
    const t = n / sampleRate;
    return MINUS_6_DBFS * Math.sin(((2 * Math.PI * 20 * seconds) / rate) * (Math.exp((rate * t) / seconds) - 1));
  });
}

function encode(pcm: StereoPcm, sampleRate: Mp3SampleRate): Uint8Array {
  const encoder = encoderOf('mp3', sampleRate);
  try {
    const body = encoder.write(pcm.left, pcm.right);
    const { head, tail } = encoder.finish();
    return Buffer.concat([head, body, tail]);
  } finally {
    encoder.free();
  }
}

interface FrameWalk {
  readonly frames: number;
  readonly kinds: ReadonlySet<number>;
}

function walkFrames(bytes: Uint8Array, sampleRate: number): FrameWalk {
  const rateIndex = sampleRate === 44100 ? 0 : sampleRate === 48000 ? 1 : 2;
  const kinds = new Set<number>();
  let frames = 0;
  let offset = 0;
  while (offset < bytes.length) {
    assert.ok(offset + 4 <= bytes.length, `a header is cut short at byte ${offset}`);
    const header = (((bytes[offset] ?? 0) << 24) | ((bytes[offset + 1] ?? 0) << 16) | ((bytes[offset + 2] ?? 0) << 8) | (bytes[offset + 3] ?? 0)) >>> 0;
    const where = `frame ${frames} at byte ${offset}`;
    assert.equal(header >>> 21, 0x7ff, `${where}: sync`);
    assert.equal((header >>> 19) & 3, 3, `${where}: MPEG-1`);
    assert.equal((header >>> 17) & 3, 1, `${where}: Layer III`);
    assert.equal((header >>> 12) & 15, 14, `${where}: 320 kbit/s`);
    assert.equal((header >>> 10) & 3, rateIndex, `${where}: sample rate`);
    assert.notEqual((header >>> 6) & 3, 3, `${where}: two channels`);
    assert.equal(header & 3, 0, `${where}: emphasis`);
    const padding = (header >>> 9) & 1;
    // ISO/IEC 11172-3: floor(144 * bitrate / sampleRate) + padding.
    offset += Math.floor((144 * 320_000) / sampleRate) + padding;
    kinds.add(header & ~((1 << 9) | (3 << 4)));
    frames++;
  }
  assert.equal(offset, bytes.length, 'the last frame ends at the last byte');
  return { frames, kinds };
}

for (const sampleRate of [32000, 44100, 48000] as const) {
  test(`at ${sampleRate} Hz the stream decodes cleanly, is what it claims, and has the frames its length implies`, (t) => {
    const input = music(SHOWCASE_XM[1], 3.3, sampleRate);
    const bytes = encode(input, sampleRate);
    const walk = walkFrames(bytes, sampleRate);
    assert.equal(walk.kinds.size, 1, 'headers differ in more than padding and mode_extension');
    const audioFrames = Math.ceil((input.left.length + 1057) / 1152);
    assert.equal(walk.frames, audioFrames + 1, '1 Info header frame plus enough audio frames for codec delay');
    const probed = probe(bytes, 'mp3');
    assert.deepEqual(probed, { codecName: 'mp3', sampleRate, channels: 2, bitRate: 320_000, frames: audioFrames });
    const decoded = decode(bytes, 'mp3', 'f32');
    assert.equal(decoded.left.length, input.left.length);
    const lag = alignmentLag(input, decoded, MAX_LAG);
    t.diagnostic(`lag ${lag} samples, ${walk.frames} stream frames (${audioFrames} audio) for ${input.left.length} samples`);
    assert.equal(lag, 0);
    assert.ok(snrDb(input, decoded, 0) > 20);
  });
}

test('gapless Info + LAME header trims decoded length to the exact sample count across rates, and empty input decodes to 0', () => {
  const crc16 = (slice: Uint8Array): number => {
    let crc = 0;
    for (const byte of slice) {
      crc ^= byte;
      for (let bit = 0; bit < 8; bit++) crc = (crc & 1) !== 0 ? (crc >>> 1) ^ 0xa001 : crc >>> 1;
    }
    return crc;
  };
  const ascii = new TextDecoder('ascii');
  const frames = 23_456;
  for (const sampleRate of [32000, 44100, 48000] as const) {
    const input: StereoPcm = {
      left: Float32Array.from({ length: frames }, (_, n) => MINUS_6_DBFS * Math.sin((2 * Math.PI * 440 * n) / sampleRate)),
      right: Float32Array.from({ length: frames }, (_, n) => MINUS_6_DBFS * Math.cos((2 * Math.PI * 660 * n) / sampleRate)),
    };
    const bytes = encode(input, sampleRate);
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const headBytes = Math.floor((144 * 320_000) / sampleRate);
    assert.equal(ascii.decode(bytes.subarray(36, 40)), 'Info', `${sampleRate}: Info magic at 36`);
    assert.equal(view.getUint32(40, false), 0x0f, `${sampleRate}: frames + bytes + TOC + scale flags`);
    assert.equal(ascii.decode(bytes.subarray(156, 165)), 'LAME3.100', `${sampleRate}: standard 156-byte LAME offset`);
    assert.equal(view.getUint32(184, false), bytes.length, `${sampleRate}: MusicLength`);
    assert.equal(view.getUint16(188, false), crc16(bytes.subarray(headBytes)), `${sampleRate}: MusicCRC over audio frames`);
    assert.equal(view.getUint16(190, false), crc16(bytes.subarray(0, 190)), `${sampleRate}: Info Tag CRC-16 over [0..190)`);
    const walk = walkFrames(bytes, sampleRate);
    assert.equal(walk.kinds.size, 1, `${sampleRate}: uniform frame header kind`);
    assert.equal(walk.frames, 23, `${sampleRate}: 1 Info + 22 audio frames`);
    assert.equal(probe(bytes, 'mp3').frames, 22, `${sampleRate}: 22 audio packets`);
    const decoded = decode(bytes, 'mp3', 'f32');
    assert.equal(decoded.left.length, frames, `${sampleRate}: exact left length`);
    assert.equal(decoded.right.length, frames, `${sampleRate}: exact right length`);
    assert.equal(alignmentLag(input, decoded, MAX_LAG), 0, `${sampleRate}: zero lag`);
  }
  for (const shortLength of [0, 1, 95, 96] as const) {
    const short = encode({ left: new Float32Array(shortLength), right: new Float32Array(shortLength) }, 48000);
    const shortView = new DataView(short.buffer, short.byteOffset, short.byteLength);
    assert.equal(shortView.getUint16(190, false), crc16(short.subarray(0, 190)), `${shortLength}: Info Tag CRC-16`);
    assert.equal(walkFrames(short, 48000).frames, 3, `${shortLength}: 1 Info + 2 audio frames`);
    assert.equal(probe(short, 'mp3').frames, 2, `${shortLength}: 2 audio packets`);
    const decodedShort = decode(short, 'mp3', 'f32');
    assert.deepEqual([decodedShort.left.length, decodedShort.right.length], [shortLength, shortLength], `${shortLength}: exact decoded count`);
  }
});

interface Fidelity {
  readonly ours: number;
  readonly ourLag: number;
  readonly lame: number;
  readonly lameLag: number;
  readonly peak: number;
}

function fidelity(input: StereoPcm, sampleRate: Mp3SampleRate): Fidelity {
  const ours = decode(encode(input, sampleRate), 'mp3', 'f32');
  const lame = decode(encodeLame(input, sampleRate), 'mp3', 'f32');
  const ourLag = alignmentLag(input, ours, MAX_LAG);
  const lameLag = alignmentLag(input, lame, MAX_LAG);
  let peak = 0;
  for (const channel of [ours.left, ours.right]) for (const sample of channel) peak = Math.max(peak, Math.abs(sample));
  return { ours: snrDb(input, ours, ourLag), ourLag, lame: snrDb(input, lame, lameLag), lameLag, peak };
}

const SYNTHETIC: readonly (readonly [string, () => StereoPcm])[] = [
  ['sine 440 Hz', () => sine(440, 44100)],
  ['sine 1000 Hz', () => sine(1000, 44100)],
  ['sine 5000 Hz', () => sine(5000, 44100)],
  ['sine 12000 Hz', () => sine(12000, 44100)],
  ['white noise', () => noise(0x2545f491, 44100)],
  ['log sweep 20 Hz to 20 kHz', () => sweep(44100)],
];

for (const [name, make] of SYNTHETIC) {
  test(`fidelity: ${name}`, (t) => {
    const measured = fidelity(make(), 44100);
    t.diagnostic(`ours ${measured.ours.toFixed(2)} dB (lag ${measured.ourLag}), libmp3lame ${measured.lame.toFixed(2)} dB (lag ${measured.lameLag})`);
    assert.equal(measured.ourLag, 0);
    if (name.startsWith('sine')) assert.ok(measured.ours >= 20, `${measured.ours} dB`);
    assert.ok(measured.ours >= measured.lame - 6, `ours ${measured.ours} dB, libmp3lame ${measured.lame} dB`);
  });
}

for (const name of SHOWCASE_XM) {
  test(`fidelity: 10 s of ${name}`, (t) => {
    const measured = fidelity(music(name, 10, 44100), 44100);
    t.diagnostic(`ours ${measured.ours.toFixed(2)} dB (lag ${measured.ourLag}), libmp3lame ${measured.lame.toFixed(2)} dB (lag ${measured.lameLag})`);
    assert.equal(measured.ourLag, 0);
    assert.ok(measured.ours >= 20, `${measured.ours} dB`);
    assert.ok(measured.ours >= measured.lame - 6, `ours ${measured.ours} dB, libmp3lame ${measured.lame} dB`);
  });
}

test('fidelity: silence decodes to silence', () => {
  const silence = signal(5, 44100, () => 0);
  const decoded = decode(encode(silence, 44100), 'mp3', 'f32');
  assert.equal(decoded.left.length, silence.left.length);
  let peak = 0;
  for (const channel of [decoded.left, decoded.right]) for (const sample of channel) peak = Math.max(peak, Math.abs(sample));
  assert.ok(peak < 1e-4, `peak ${peak}`);
});

test('the encoder refuses what its contract excludes', () => {
  const encoder = encoderOf('mp3', 44100);
  assert.throws(() => encoder.write(new Float32Array(3), new Float32Array(2)), /different numbers/);
  assert.throws(() => encoder.write(Float32Array.of(0, Number.NaN), new Float32Array(2)), /not finite/);
  assert.equal(encoder.write(new Float32Array(10), new Float32Array(10)).length, 0, 'no frame is complete yet');
  assert.ok(encoder.finish().tail.length > 0);
  assert.throws(() => encoder.finish(), /finished after it was finished/);
  assert.throws(() => encoder.write(new Float32Array(1), new Float32Array(1)), /after it was finished/);
  encoder.free();
  encoder.free();
  assert.throws(() => encoder.finish(), /finished after it was freed/);
  assert.throws(() => encoder.write(new Float32Array(1), new Float32Array(1)), /after it was freed/);
});
