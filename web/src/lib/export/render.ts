// Buffers are reused per block; encoded bytes flush into Blob parts every GATHER_BYTES to bound worker heap.
import type { ModFilter, InterpolationMode } from '../engine/protocol.ts';
import type { SongSession } from '../wasm-host.ts';
import type { FileBytes, StreamEncoder } from './encoder.ts';

export const EXPORT_BLOCK_FRAMES = 8192;

const GATHER_BYTES = 8 * 1024 * 1024;

interface Listening {
  readonly muted: readonly number[];
  readonly interpolation: InterpolationMode;
  readonly modFilter: ModFilter;
}

interface RenderedSong {
  readonly frames: number;
  readonly file: Blob;
}

/** Renders 0-based subsong into encoder and calls finish(); frees its own EngineSession, leaving encoder.free() to the caller. */
export function renderSong(
  song: SongSession,
  sampleRate: number,
  blockFrames: number,
  encoder: StreamEncoder,
  onProgress: (done: number) => void,
  listening: Listening,
  subsong = 0,
): RenderedSong {
  if (!Number.isInteger(blockFrames) || blockFrames <= 0)
    throw new RangeError(`a render block of ${blockFrames} frames is not a positive integer`);
  const frames = song.measureSong(subsong, sampleRate, 'none').frames;
  if (frames < 1) throw new Error(`a song measured ${frames} frames long`);
  const engine = song.engine({ sampleRate, mode: 'pass', snapshotFrames: 'none', song: subsong });
  try {
    engine.setInterpolation(listening.interpolation);
    engine.setModFilter(listening.modFilter);
    for (const channel of listening.muted) engine.setMuted(channel, true);
    const left = new Float32Array(blockFrames);
    const right = new Float32Array(blockFrames);
    const parts: Blob[] = [];
    let pending: FileBytes[] = [];
    let pendingBytes = 0;
    for (let rendered = 0; rendered < frames; ) {
      const count = Math.min(blockFrames, frames - rendered);
      engine.render(left, right, count, 0);
      const bytes =
        count === blockFrames ? encoder.write(left, right) : encoder.write(left.subarray(0, count), right.subarray(0, count));
      if (bytes.length > 0) {
        pending.push(bytes);
        pendingBytes += bytes.length;
      }
      if (pendingBytes >= GATHER_BYTES) {
        parts.push(new Blob(pending));
        pending = [];
        pendingBytes = 0;
      }
      rendered += count;
      onProgress(rendered / frames);
    }
    const { head, tail } = encoder.finish();
    return { frames, file: new Blob([head, ...parts, ...pending, tail]) };
  } finally {
    engine.free();
  }
}
