import { spawnSync } from 'node:child_process';
import { EXPORT_RATE } from '../../web/src/lib/export/job.ts';
import { EXPORT_BLOCK_FRAMES } from '../../web/src/lib/export/render.ts';
import { ensureStagedTestBinary } from './cli-core-and-wav.ts';
import { showcaseModule, type ShowcaseName } from './showcase-modules.ts';
import { encoderOf } from './export.ts';
import { getShippedHost } from './wasm-host.ts';

export const REPO_ROOT = new URL('../..', import.meta.url).pathname;

export type NativeFormat = 'wav' | 'flac' | 'mp3' | 'ogg';

export interface Frames {
  readonly left: Float32Array;
  readonly right: Float32Array;
}

function parityBinary(): string {
  return ensureStagedTestBinary(REPO_ROOT, 'lighttracker-encoders', 'encode_parity', ['--profile', 'program'], 'encode_parity');
}

function run(args: readonly string[], input: Uint8Array): Buffer {
  const result = spawnSync(parityBinary(), [...args], { input, maxBuffer: 1 << 30 });
  if (result.status !== 0) throw new Error(`encode_parity ${args.join(' ')} failed (${String(result.status)}): ${String(result.stderr)}`);
  return result.stdout;
}

export function pageFile(format: NativeFormat, frames: Frames, chunk = EXPORT_BLOCK_FRAMES): Uint8Array {
  const encoder = encoderOf(format, EXPORT_RATE);
  try {
    const writes: Uint8Array[] = [];
    for (let from = 0; from < frames.left.length; from += chunk) {
      writes.push(encoder.write(frames.left.subarray(from, from + chunk), frames.right.subarray(from, from + chunk)));
    }
    const { head, tail } = encoder.finish();
    return Buffer.concat([head, ...writes, tail]);
  } finally {
    encoder.free();
  }
}

export function nativeFile(format: NativeFormat, frames: Frames, chunk = EXPORT_BLOCK_FRAMES): Uint8Array {
  const interleaved = new Float32Array(2 * frames.left.length);
  for (let i = 0; i < frames.left.length; i += 1) {
    interleaved[2 * i] = frames.left[i] ?? 0;
    interleaved[2 * i + 1] = frames.right[i] ?? 0;
  }
  return run(['--encode', format, String(EXPORT_RATE), String(chunk)], new Uint8Array(interleaved.buffer));
}

function uniform(seed: number): () => number {
  let state = seed;
  return () => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    return (state >>> 0) / 2 ** 32;
  };
}

function signal(frames: number, left: (n: number) => number, right: (n: number) => number): Frames {
  return { left: Float32Array.from({ length: frames }, (_, n) => left(n)), right: Float32Array.from({ length: frames }, (_, n) => right(n)) };
}

export function testSignals(): readonly { readonly name: string; readonly frames: Frames }[] {
  const noise = uniform(0x2545f491);
  const noiseRight = uniform(0x9e3779b9);
  const sweep = (n: number): number => 1.5 * Math.sin(2 * Math.PI * 20 * (Math.exp(n / 9000) - 1));
  return [
    { name: 'silence', frames: signal(10_000, () => 0, () => 0) },
    { name: 'a full-scale square, right inverted', frames: signal(20_000, (n) => (n % 100 < 50 ? 1 : -1), (n) => (n % 100 < 50 ? -1 : 1)) },
    { name: 'seeded noise, the channels apart', frames: signal(30_000, () => 0.6 * noise() - 0.3, () => 0.6 * noiseRight() - 0.3) },
    { name: 'a sweep clipped past full scale, right a quiet copy', frames: signal(50_000, sweep, (n) => 0.01 * sweep(n)) },
    { name: 'a tone and noise, the same in both channels', frames: signal(12_345, (n) => 0.5 * Math.sin(n / 7) + 0.01 * noise(), (n) => 0.5 * Math.sin(n / 7) + 0.01 * noise()) },
    { name: 'a lone frame', frames: signal(1, () => 0.25, () => -0.25) },
    { name: 'a block less one frame', frames: signal(4095, (n) => Math.sin(n / 50), () => 0.5) },
    { name: 'a block and one frame', frames: signal(4097, (n) => (n === 4096 ? 0.9 : Math.sin(n / 50)), (n) => Math.sin(n / 51)) },
  ];
}

export function referenceSong(name: ShowcaseName, seconds: number): Frames {
  const opened = getShippedHost().openSong(showcaseModule(name));
  if (!opened.ok) throw new Error(`${name} does not parse`);
  const frames = Math.round(seconds * EXPORT_RATE);
  const left = new Float32Array(frames);
  const right = new Float32Array(frames);
  const engine = opened.value.engine({ sampleRate: EXPORT_RATE, mode: 'pass', snapshotFrames: 'none' });
  try {
    for (let rendered = 0; rendered < frames; rendered += EXPORT_BLOCK_FRAMES) {
      engine.render(left, right, Math.min(EXPORT_BLOCK_FRAMES, frames - rendered), rendered);
    }
  } finally {
    engine.free();
    opened.value.free();
  }
  return { left, right };
}
