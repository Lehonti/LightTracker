import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import fc from 'fast-check';
import { firstDifference } from '../../../../test/support/difference.ts';
import { encoderOf } from '../../../../test/support/export.ts';
import { alignmentLag, decode, probe, snrDb } from '../../../../test/support/ffmpeg.ts';
import type { Container } from '../../../../test/support/ffmpeg.ts';
import { showcaseAudio } from '../../../../test/support/fixtures.ts';
import { SHOWCASE_XM } from '../../../../test/support/showcase-modules.ts';
import type { StreamEncoder } from './encoder.ts';

const RATE = 44100;
const MINUS_6_DBFS = 10 ** (-6 / 20);

interface Input {
  readonly name: string;
  readonly left: Float32Array;
  readonly right: Float32Array;
}

function tone(name: string, seconds: number, at: (frame: number) => readonly [number, number]): Input {
  const left = new Float32Array(seconds * RATE);
  const right = new Float32Array(seconds * RATE);
  for (let frame = 0; frame < left.length; frame += 1) [left[frame], right[frame]] = at(frame);
  return { name, left, right };
}

function noise(seconds: number): Input {
  const frames = seconds * RATE;
  const [values] = fc.sample(fc.array(fc.noBias(fc.integer({ min: -32768, max: 32767 })), { minLength: 2 * frames, maxLength: 2 * frames }), {
    seed: 4242,
    numRuns: 1,
  });
  const at = (index: number): number => ((values?.[index] ?? 0) / 32768) * 0.5;
  return tone('white noise', seconds, (frame) => [at(2 * frame), at(2 * frame + 1)]);
}

const sine = (frequency: number) => (frame: number) => MINUS_6_DBFS * Math.sin((2 * Math.PI * frequency * frame) / RATE);
const MUSIC: Input = { name: 'music', ...showcaseAudio(SHOWCASE_XM[0], 10, RATE) };
const INPUTS: readonly Input[] = [
  tone('silence', 2.5, () => [0, 0]),
  tone('sine 440 Hz', 2.5, (frame) => [sine(440)(frame), sine(440)(frame)]),
  tone('sine 5000 Hz', 2.5, (frame) => [sine(5000)(frame), sine(5000)(frame)]),
  noise(2.5),
  tone('full-scale square', 2.5, (frame) => (Math.floor((2 * 441 * frame) / RATE) % 2 === 0 ? [1, -1] : [-1, 1])),
  MUSIC,
];

const CONTAINERS = ['wav', 'flac', 'ogg', 'mp3'] as const satisfies readonly Container[];
type Held = (typeof CONTAINERS)[number];
const ENCODERS = {
  wav: () => encoderOf('wav', RATE),
  flac: () => encoderOf('flac', RATE),
  ogg: () => encoderOf('ogg', RATE),
  mp3: () => encoderOf('mp3', RATE),
} as const satisfies Record<Held, () => StreamEncoder>;

function encode(container: Held, input: Input, chunks: readonly number[]): Uint8Array {
  const encoder = ENCODERS[container]();
  const writes: Uint8Array[] = [];
  for (let from = 0, index = 0; from < input.left.length; index += 1) {
    const to = Math.min(input.left.length, from + (chunks[index % chunks.length] ?? input.left.length));
    writes.push(encoder.write(input.left.subarray(from, to), input.right.subarray(from, to)));
    from = to;
  }
  const { head, tail } = encoder.finish();
  encoder.free();
  return Buffer.concat([head, ...writes, tail]);
}

test('WAV and FLAC decode to identical 16-bit PCM samples, and FLAC carries their MD5', (t) => {
  for (const input of INPUTS) {
    const wav = encode('wav', input, []);
    const flac = encode('flac', input, []);
    const wavSamples = decode(wav, 'wav', 's16');
    // decode throws on any ffmpeg stderr (including frame CRC mismatches).
    const flacSamples = decode(flac, 'flac', 's16');
    assert.equal(wavSamples.left.length, input.left.length, `${input.name}: WAV length`);
    assert.equal(firstDifference(flacSamples, wavSamples), undefined, `${input.name}: FLAC vs WAV`);
    assert.equal(Buffer.from(flac.subarray(26, 42)).toString('hex'), createHash('md5').update(wav.subarray(44)).digest('hex'), `${input.name}: MD5`);
    t.diagnostic(`${input.name}: FLAC ${flac.length} bytes = ${((100 * flac.length) / wav.length).toFixed(1)}% of WAV ${wav.length}`);
  }
});

test('FLAC compresses the music to under 65% of the WAV', (t) => {
  const ratio = encode('flac', MUSIC, []).length / encode('wav', MUSIC, []).length;
  t.diagnostic(`music: FLAC / WAV = ${ratio.toFixed(4)}`);
  assert.ok(ratio < 0.65, `ratio ${ratio}`);
});

// Vorbis I spec 4.2.2: upper nibble of byte 28 in identification header.
function longBlock(file: Uint8Array): number {
  const at = Buffer.from(file).indexOf('\x01vorbis', 0, 'latin1');
  assert.ok(at >= 0, 'no identification header');
  return 1 << ((file[at + 28] ?? 0) >> 4);
}

test('Vorbis decodes cleanly at its rate and length, and stays faithful to the input', (t) => {
  for (const input of INPUTS) {
    const file = encode('ogg', input, []);
    const { codecName, channels, sampleRate } = probe(file, 'ogg');
    assert.deepEqual({ codec: codecName, channels, sampleRate }, { codec: 'vorbis', channels: 2, sampleRate: RATE }, input.name);
    const decoded = decode(file, 'ogg', 'f32');
    const frames = decoded.left.length;
    assert.ok(Math.abs(frames - input.left.length) <= longBlock(file), `${input.name}: ${frames} frames for ${input.left.length}`);
    if (input.name === 'music' || input.name.startsWith('sine')) {
      const lag = alignmentLag(input, decoded, 512);
      const snr = snrDb(input, decoded, lag);
      t.diagnostic(`${input.name}: ${file.length} bytes, ${frames} frames for ${input.left.length}, lag ${lag}, SNR ${snr.toFixed(2)} dB`);
      assert.ok(snr >= 25, `${input.name} SNR ${snr} dB`);
    }
  }
});

const EXCERPT: Input = { name: 'music excerpt', left: MUSIC.left.subarray(0, 1.5 * RATE), right: MUSIC.right.subarray(0, 1.5 * RATE) };

for (const container of CONTAINERS) {
  test(`${container}: the file is the same however the input is cut, on every run`, () => {
    const whole = encode(container, EXCERPT, []);
    assert.deepEqual(encode(container, EXCERPT, []), whole, 'a second run');
    assert.deepEqual(encode(container, EXCERPT, [1]), whole, 'one frame at a time');
    fc.assert(
      fc.property(fc.array(fc.integer({ min: 1, max: 5000 }), { minLength: 1, maxLength: 40 }), (chunks) => {
        assert.deepEqual(encode(container, EXCERPT, chunks), whole);
      }),
      { seed: 0x5eed, numRuns: 6 },
    );
  });

  test(`${container}: free is safe twice, finished or not`, () => {
    const finished = ENCODERS[container]();
    finished.write(EXCERPT.left.subarray(0, 5000), EXCERPT.right.subarray(0, 5000));
    finished.finish();
    finished.free();
    finished.free();
    const abandoned = ENCODERS[container]();
    abandoned.write(EXCERPT.left.subarray(0, 5000), EXCERPT.right.subarray(0, 5000));
    abandoned.free();
    abandoned.free();
    assert.throws(() => abandoned.write(new Float32Array(1), new Float32Array(1)), /after it was freed/);
    assert.throws(() => abandoned.finish(), /after it was freed/);
  });
}
