import type { FileFailure } from './app/failure.ts';
import type { PlayAs } from './engine/protocol.ts';
import type { CellWords, Parsed, SongTimeline } from './module.ts';
import type { Result } from './result.ts';

interface Summary {
  readonly title: string;
  readonly channels: number;
  readonly seconds: number;
}

export type SummaryOutcome = Result<Summary, FileFailure>;
export type SongOutcome = Result<
  {
    readonly parsed: Parsed;
    readonly timeline: SongTimeline;
    readonly words: CellWords;
    /** 0-based measured subsong (falls back to 0 if requested index is out of range). */
    readonly subsong: number;
    readonly subsongs: number;
    /** Subsong 0 duration shown in the playlist regardless of active subsong. */
    readonly firstSeconds: number;
  },
  FileFailure
>;

export type InspectorRequest =
  | { readonly id: number; readonly kind: 'summary'; readonly file: Blob; readonly playAs: PlayAs }
  | { readonly id: number; readonly kind: 'song'; readonly file: Blob; readonly subsong: number; readonly playAs: PlayAs };

export type InspectorReply =
  | { readonly id: number; readonly kind: 'summary'; readonly outcome: SummaryOutcome }
  | { readonly id: number; readonly kind: 'song'; readonly outcome: SongOutcome };

export const MEASURE_RATE = 48000;

function collectOwnedBuffer(found: Set<ArrayBuffer>, view: ArrayBufferView | undefined): void {
  if (
    view !== undefined &&
    view.buffer instanceof ArrayBuffer &&
    view.buffer.byteLength > 0 &&
    view.byteOffset === 0 &&
    view.byteLength === view.buffer.byteLength
  ) {
    found.add(view.buffer);
  }
}

/** Deduplicated whole-owned ArrayBuffers for postMessage transfer; skips subarrays sharing a larger buffer. */
export function transferableBuffers(parsed: Parsed, words: CellWords): ArrayBuffer[] {
  const found = new Set<ArrayBuffer>();
  for (const instrument of parsed.module.instruments) {
    for (const sample of instrument.samples) {
      collectOwnedBuffer(found, sample.data);
      collectOwnedBuffer(found, sample.rightData);
      collectOwnedBuffer(found, sample.opl);
    }
  }
  collectOwnedBuffer(found, words.effectKeys);
  return [...found];
}
