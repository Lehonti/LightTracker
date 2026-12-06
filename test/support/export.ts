import { readFileSync } from 'node:fs';
import { DEFAULT_MOD_FILTER, DEFAULT_INTERPOLATION } from '../../web/src/lib/engine/protocol.ts';
import type { StreamEncoder } from '../../web/src/lib/export/encoder.ts';
import type { Format } from '../../web/src/lib/export/job.ts';
import type { renderSong } from '../../web/src/lib/export/render.ts';
import { createVorbisEncoder } from '../../web/src/lib/export/vorbis.ts';
import { createWasmEncoder } from '../../web/src/lib/export/wasm-encoder.ts';
import { unreachable } from '../../web/src/lib/result.ts';
import type { ShippedWasmHost } from '../../web/src/lib/wasm-host.ts';
import { getShippedHost, loadShippedWasmModuleSync } from './wasm-host.ts';

const OGG_WASM = new WebAssembly.Module(readFileSync(new URL('../../node_modules/wasm-media-encoders/wasm/ogg.wasm', import.meta.url)));

type Listening = Parameters<typeof renderSong>[5];

export const DEFAULT_LISTENING: Listening = { muted: [], interpolation: DEFAULT_INTERPOLATION, modFilter: DEFAULT_MOD_FILTER };

export function encoderOf(format: Format, sampleRate: number): StreamEncoder {
  switch (format) {
    case 'wav':
    case 'flac':
    case 'mp3':
      return createWasmEncoder(loadShippedWasmModuleSync(), format, sampleRate);
    case 'ogg':
      return createVorbisEncoder(OGG_WASM, sampleRate);
    default:
      return unreachable(format);
  }
}

export function counting(encoder: StreamEncoder): { readonly encoder: StreamEncoder; readonly written: () => number } {
  let written = 0;
  return {
    encoder: {
      write(left: Float32Array, right: Float32Array) {
        written += left.length;
        return encoder.write(left, right);
      },
      finish: () => encoder.finish(),
      free: () => { encoder.free(); },
    },
    written: () => written,
  };
}

const CHUNK_FRAMES = 4096;

export function expectedPcm(
  songBytes: Uint8Array,
  sampleRate: number,
  frames: number,
  listening: Listening,
  host: ShippedWasmHost = getShippedHost(),
): Uint8Array {
  const opened = host.openSong(songBytes);
  if (!opened.ok) {
    throw new Error(`expectedPcm: openSong refused module (${opened.error.kind})`);
  }
  const song = opened.value;
  let engine;
  try {
    engine = song.engine({ sampleRate, mode: 'pass', snapshotFrames: 'none' });
  } finally {
    song.free();
  }
  const wav = encoderOf('wav', sampleRate);
  try {
    engine.setInterpolation(listening.interpolation);
    engine.setModFilter(listening.modFilter);
    for (const channel of listening.muted) engine.setMuted(channel, true);
    const left = new Float32Array(CHUNK_FRAMES);
    const right = new Float32Array(CHUNK_FRAMES);
    const pcm = new Uint8Array(frames * 4);
    for (let frame = 0; frame < frames; frame += CHUNK_FRAMES) {
      const count = Math.min(CHUNK_FRAMES, frames - frame);
      engine.render(left, right, count, 0);
      const chunk = wav.write(left.subarray(0, count), right.subarray(0, count));
      pcm.set(chunk, frame * 4);
    }
    wav.finish();
    return pcm;
  } finally {
    wav.free();
    engine.free();
  }
}
