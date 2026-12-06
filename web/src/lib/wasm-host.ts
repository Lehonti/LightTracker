// Each open song owns its own WebAssembly.Instance so linear memory drops on free(); cached views refresh on growth.
import {
  MOD_FILTERS,
  INTERPOLATION_MODES,
  PLAY_AS_MODES,
  type ModFilter,
  type ChannelView,
  type EngineView,
  type InterpolationMode,
  type PlayAs,
  type PlaybackMode,
} from './engine/protocol.ts';
import type { ReadFormat } from './formats.ts';
import { MODULE_MAX_BYTES, type CellWords, type ModuleError, type Parsed, type SongTimeline } from './module.ts';
import { err, ok, type Result } from './result.ts';
import {
  decodeShippedCellWords,
  decodeShippedModuleError,
  decodeShippedParsed,
  decodeShippedPassFacts,
  formatFromShippedTag,
} from './wasm-wire.ts';

export interface PassFacts extends SongTimeline {
  readonly sampleRate: number;
  readonly frames: number;
  /** First songFrame per order * stride + row, or -1 if unreached. */
  readonly rows: Float64Array;
  /** First songFrame per order, or -1 if unreached. */
  readonly orders: Float64Array;
  /** songFrame of each periodic internal snapshot. */
  readonly snapshotFrames: Float64Array;
}

interface EngineOptions {
  readonly sampleRate: number;
  readonly mode: PlaybackMode;
  readonly snapshotFrames?: number | 'none';
  readonly song?: number;
}

export interface EngineSession {
  view(): EngineView;
  ended(): boolean;
  songFrame(): number;
  loopCount(): number;
  mode(): PlaybackMode;
  setMode(mode: PlaybackMode): void;
  stereoSeparation(): number;
  setStereoSeparation(percent: number): void;
  interpolation(): InterpolationMode;
  setInterpolation(mode: InterpolationMode): void;
  modFilter(): ModFilter;
  /** Applies from next rendered frame (settled without click); throws RangeError if unknown. */
  setModFilter(model: ModFilter): void;
  gainDb(): number;
  setGainDb(db: number): void;
  setMuted(channel: number, muted: boolean): void;
  seek(order: number, row: number): void;
  seekFrame(frame: number): void;
  render(left: Float32Array, right: Float32Array, frames: number, offset: number): void;
  free(): void;
}

export interface SongSession {
  facts(): Parsed;
  words(): CellWords;
  songCount(): number;
  measure(sampleRate: number, snapshotFrames?: number | 'none'): PassFacts;
  measureSong(songIndex: number, sampleRate: number, snapshotFrames?: number | 'none'): PassFacts;
  engine(options: EngineOptions): EngineSession;
  free(): void;
}

interface ShippedWasmHostOptions {
  readonly cacheRenderViews: boolean;
}

export interface ShippedWasmHost {
  formatOf(bytes: Uint8Array): ReadFormat | undefined;
  openSong(bytes: Uint8Array): Result<SongSession, ModuleError>;
  openSongWith(bytes: Uint8Array, playAs: PlayAs): Result<SongSession, ModuleError>;
  liveSessions(): number;
  passesMeasured(): number;
  liveInstances(): number;
  memoryBytes(): number;
}

type WasmFn0 = () => number;
type WasmFn1 = (a: number) => number;
type WasmFn2 = (a: number, b: number) => number;
type WasmFn3 = (a: number, b: number, c: number) => number;
type WasmFn4 = (a: number, b: number, c: number, d: number) => number;

interface BoundShippedExports {
  readonly memory: WebAssembly.Memory;
  readonly lt_input_buf_ptr: WasmFn1;
  readonly lt_out_ptr: WasmFn0;
  readonly lt_out_len: WasmFn0;
  readonly lt_format_of: WasmFn1;
  readonly lt_song_open: WasmFn1;
  readonly lt_song_open_with: WasmFn2;
  readonly lt_song_free: WasmFn1;
  readonly lt_song_facts: WasmFn1;
  readonly lt_song_words: WasmFn1;
  readonly lt_song_count: WasmFn1;
  readonly lt_song_measure: WasmFn2;
  readonly lt_song_measure_subsong: WasmFn3;
  readonly lt_engine_new: WasmFn3;
  readonly lt_engine_new_subsong: WasmFn4;
  readonly lt_engine_free: WasmFn1;
  readonly lt_engine_render_left_ptr: WasmFn1;
  readonly lt_engine_render_right_ptr: WasmFn1;
  readonly lt_engine_render: WasmFn3;
  readonly lt_engine_view_ptr: WasmFn1;
  readonly lt_engine_view_len: WasmFn1;
  readonly lt_engine_view: WasmFn1;
  readonly lt_engine_seek: WasmFn3;
  readonly lt_engine_seek_frame: WasmFn2;
  readonly lt_engine_set_muted: WasmFn3;
  readonly lt_engine_set_mode: WasmFn2;
  readonly lt_engine_mode: WasmFn1;
  readonly lt_engine_set_stereo_separation: WasmFn2;
  readonly lt_engine_stereo_separation: WasmFn1;
  readonly lt_engine_interpolation: WasmFn1;
  readonly lt_engine_set_interpolation: WasmFn2;
  readonly lt_engine_mod_filter: WasmFn1;
  readonly lt_engine_set_mod_filter: WasmFn2;
  readonly lt_engine_gain_db: WasmFn1;
  readonly lt_engine_set_gain_db: WasmFn2;
  readonly lt_engine_ended: WasmFn1;
  readonly lt_engine_song_frame: WasmFn1;
  readonly lt_engine_loop_count: WasmFn1;
  readonly lt_live_sessions: WasmFn0;
}

interface SongInstanceOwner {
  exports: BoundShippedExports | undefined;
  refCount: number;
  trapped: boolean;
  cachedF32: Float32Array | undefined;
  cachedF64: Float64Array | undefined;
}

const INVALID_U32 = 0xffff_ffff;
const MODE_PASS = 0;
const MODE_LOOP = 1;
const VIEW_HEADER_F64S = 13;
const VIEW_CHANNEL_STRIDE_F64S = 9;

const allLiveOwners = new Set<SongInstanceOwner>();
let totalLeakedSessionsCount = 0;
let totalPassesMeasuredCount = 0;

function poisonOwner(owner: SongInstanceOwner): void {
  owner.trapped = true;
  owner.exports = undefined;
  owner.cachedF32 = undefined;
  owner.cachedF64 = undefined;
}

function liveOwnerExports(
  owner: SongInstanceOwner,
  handleId: number,
  kind: 'song' | 'engine',
): BoundShippedExports {
  if (handleId === 0) {
    throw new Error(`${kind} session used after free`);
  }
  if (owner.trapped) {
    throw new WebAssembly.RuntimeError(`${kind} session WebAssembly instance trapped`);
  }
  const ex = owner.exports;
  if (ex === undefined) {
    throw new Error(`${kind} session used after free`);
  }
  return ex;
}

function rethrowOwnerError(owner: SongInstanceOwner, error: unknown): never {
  if (error instanceof WebAssembly.RuntimeError) {
    poisonOwner(owner);
  }
  throw error;
}

function withOwner<T>(
  owner: SongInstanceOwner,
  handleId: number,
  kind: 'song' | 'engine',
  call: (wasm: BoundShippedExports) => T,
): T {
  const wasm = liveOwnerExports(owner, handleId, kind);
  try {
    return call(wasm);
  } catch (error: unknown) {
    rethrowOwnerError(owner, error);
  }
}

function ownerLiveSessions(owner: SongInstanceOwner): number {
  if (owner.trapped) return owner.refCount;
  const ex = owner.exports;
  if (ex === undefined) return 0;
  try {
    return ex.lt_live_sessions() >>> 0;
  } catch (error: unknown) {
    if (error instanceof WebAssembly.RuntimeError) {
      poisonOwner(owner);
      return owner.refCount;
    }
    throw error;
  }
}

function sumOwnerLiveSessions(owners: ReadonlySet<SongInstanceOwner>): number {
  let total = 0;
  for (const owner of owners) {
    total += ownerLiveSessions(owner);
  }
  return total;
}

export function shippedHostLiveSessions(): number {
  return sumOwnerLiveSessions(allLiveOwners) + totalLeakedSessionsCount;
}

export function shippedHostPassesMeasured(): number {
  return totalPassesMeasuredCount;
}

export function shippedHostLiveInstances(): number {
  return allLiveOwners.size;
}

function sumOwnerMemoryBytes(owners: ReadonlySet<SongInstanceOwner>): number {
  let total = 0;
  for (const owner of owners) total += owner.exports?.memory.buffer.byteLength ?? 0;
  return total;
}

export function shippedHostMemoryBytes(): number {
  return sumOwnerMemoryBytes(allLiveOwners);
}

function bindFn<F>(exportsObj: WebAssembly.Exports, name: string): F {
  const value: unknown = exportsObj[name];
  if (typeof value !== 'function') {
    throw new TypeError(`shipped WebAssembly module missing function export '${name}'`);
  }
  return value as F;
}

function bindExports(instance: WebAssembly.Instance): BoundShippedExports {
  const raw = instance.exports;
  const mem: unknown = raw['memory'];
  if (!(mem instanceof WebAssembly.Memory)) {
    throw new TypeError('shipped WebAssembly module missing exported memory');
  }
  return {
    memory: mem,
    lt_input_buf_ptr: bindFn(raw, 'lt_input_buf_ptr'),
    lt_out_ptr: bindFn(raw, 'lt_out_ptr'),
    lt_out_len: bindFn(raw, 'lt_out_len'),
    lt_format_of: bindFn(raw, 'lt_format_of'),
    lt_song_open: bindFn(raw, 'lt_song_open'),
    lt_song_open_with: bindFn(raw, 'lt_song_open_with'),
    lt_song_free: bindFn(raw, 'lt_song_free'),
    lt_song_facts: bindFn(raw, 'lt_song_facts'),
    lt_song_words: bindFn(raw, 'lt_song_words'),
    lt_song_count: bindFn(raw, 'lt_song_count'),
    lt_song_measure: bindFn(raw, 'lt_song_measure'),
    lt_song_measure_subsong: bindFn(raw, 'lt_song_measure_subsong'),
    lt_engine_new: bindFn(raw, 'lt_engine_new'),
    lt_engine_new_subsong: bindFn(raw, 'lt_engine_new_subsong'),
    lt_engine_free: bindFn(raw, 'lt_engine_free'),
    lt_engine_render_left_ptr: bindFn(raw, 'lt_engine_render_left_ptr'),
    lt_engine_render_right_ptr: bindFn(raw, 'lt_engine_render_right_ptr'),
    lt_engine_render: bindFn(raw, 'lt_engine_render'),
    lt_engine_view_ptr: bindFn(raw, 'lt_engine_view_ptr'),
    lt_engine_view_len: bindFn(raw, 'lt_engine_view_len'),
    lt_engine_view: bindFn(raw, 'lt_engine_view'),
    lt_engine_seek: bindFn(raw, 'lt_engine_seek'),
    lt_engine_seek_frame: bindFn(raw, 'lt_engine_seek_frame'),
    lt_engine_set_muted: bindFn(raw, 'lt_engine_set_muted'),
    lt_engine_set_mode: bindFn(raw, 'lt_engine_set_mode'),
    lt_engine_mode: bindFn(raw, 'lt_engine_mode'),
    lt_engine_set_stereo_separation: bindFn(raw, 'lt_engine_set_stereo_separation'),
    lt_engine_stereo_separation: bindFn(raw, 'lt_engine_stereo_separation'),
    lt_engine_interpolation: bindFn(raw, 'lt_engine_interpolation'),
    lt_engine_set_interpolation: bindFn(raw, 'lt_engine_set_interpolation'),
    lt_engine_mod_filter: bindFn(raw, 'lt_engine_mod_filter'),
    lt_engine_set_mod_filter: bindFn(raw, 'lt_engine_set_mod_filter'),
    lt_engine_gain_db: bindFn(raw, 'lt_engine_gain_db'),
    lt_engine_set_gain_db: bindFn(raw, 'lt_engine_set_gain_db'),
    lt_engine_ended: bindFn(raw, 'lt_engine_ended'),
    lt_engine_song_frame: bindFn(raw, 'lt_engine_song_frame'),
    lt_engine_loop_count: bindFn(raw, 'lt_engine_loop_count'),
    lt_live_sessions: bindFn(raw, 'lt_live_sessions'),
  };
}

function stageBytes(ex: BoundShippedExports, bytes: Uint8Array): void {
  const len = bytes.byteLength;
  const ptr = ex.lt_input_buf_ptr(len) >>> 0;
  if (len > 0 && ptr === 0) {
    throw new RangeError(`shipped WebAssembly failed to allocate ${len}-byte input buffer`);
  }
  if (len > 0) {
    new Uint8Array(ex.memory.buffer, ptr, len).set(bytes);
  }
}

function readOutSlice(ex: BoundShippedExports): Uint8Array {
  const ptr = ex.lt_out_ptr() >>> 0;
  const len = ex.lt_out_len() >>> 0;
  return new Uint8Array(ex.memory.buffer, ptr, len);
}

function validateSnapshotFrames(snapshotFrames: number | 'none' | undefined): void {
  if (snapshotFrames === undefined || snapshotFrames === 'none') return;
  if (!Number.isFinite(snapshotFrames) || snapshotFrames < 1) {
    throw new RangeError(`snapshotFrames must be 'none' or finite >= 1, got ${String(snapshotFrames)}`);
  }
}

function validateSongIndex(songIndex: number): number {
  if (!Number.isInteger(songIndex) || songIndex < 0 || songIndex > INVALID_U32) {
    throw new RangeError(`song index must be a non-negative u32 integer, got ${String(songIndex)}`);
  }
  return songIndex;
}

function getCachedF32(owner: SongInstanceOwner, memory: WebAssembly.Memory): Float32Array {
  const buf = memory.buffer;
  if (owner.cachedF32 === undefined || owner.cachedF32.buffer !== buf) {
    owner.cachedF32 = new Float32Array(buf);
  }
  return owner.cachedF32;
}

function getCachedF64(owner: SongInstanceOwner, memory: WebAssembly.Memory): Float64Array {
  const buf = memory.buffer;
  if (owner.cachedF64 === undefined || owner.cachedF64.buffer !== buf) {
    owner.cachedF64 = new Float64Array(buf);
  }
  return owner.cachedF64;
}

function cloneCellWords(words: CellWords): CellWords {
  const effectKeys = new Uint16Array(new ArrayBuffer(words.effectKeys.byteLength));
  effectKeys.set(words.effectKeys);
  return {
    notes: [...words.notes],
    instruments: [...words.instruments],
    volumes: [...words.volumes],
    effectKeys,
    effectWords: [...words.effectWords],
  };
}

function safeWasmFree(fn: WasmFn1, handle: number): boolean {
  try {
    fn(handle);
    return true;
  } catch (error: unknown) {
    // Prior WASM trap may leave the instance poisoned; teardown must still finish cleanly.
    if (error instanceof WebAssembly.RuntimeError) return false;
    throw error;
  }
}

export function createShippedWasmHost(
  module: WebAssembly.Module,
  options: ShippedWasmHostOptions,
): ShippedWasmHost {
  if (!(module instanceof WebAssembly.Module)) {
    throw new TypeError('createShippedWasmHost requires a compiled WebAssembly.Module');
  }
  const { cacheRenderViews } = options;
  const liveOwners = new Set<SongInstanceOwner>();
  let leakedSessionsCount = 0;
  let passesMeasuredCount = 0;

  const instantiate = (): BoundShippedExports => bindExports(new WebAssembly.Instance(module, {}));

  const releaseOwnerHandle = (
    owner: SongInstanceOwner,
    freeFn: ((ex: BoundShippedExports) => boolean) | undefined,
  ): void => {
    const ex = owner.exports;
    owner.refCount -= 1;
    try {
      const okFree = ex !== undefined && freeFn !== undefined && !owner.trapped ? freeFn(ex) : !owner.trapped;
      if (!okFree) poisonOwner(owner);
      if (owner.refCount === 0 && ex !== undefined && okFree) {
        let leaked = 0;
        try {
          leaked = ex.lt_live_sessions() >>> 0;
        } catch (error: unknown) {
          if (error instanceof WebAssembly.RuntimeError) {
            poisonOwner(owner);
          } else {
            throw error;
          }
        }
        if (leaked > 0) {
          leakedSessionsCount += leaked;
          totalLeakedSessionsCount += leaked;
        }
      }
    } finally {
      if (owner.refCount === 0) {
        owner.exports = undefined;
        owner.cachedF32 = undefined;
        owner.cachedF64 = undefined;
        liveOwners.delete(owner);
        allLiveOwners.delete(owner);
      }
    }
  };

  const openSongFromWasm = (
    bytes: Uint8Array,
    openHandle: (ex: BoundShippedExports, len: number) => number,
  ): Result<SongSession, ModuleError> => {
    if (bytes.byteLength > MODULE_MAX_BYTES) {
      return err({ kind: 'tooLarge', bytes: bytes.byteLength });
    }
    const ex = instantiate();
    stageBytes(ex, bytes);
    const initialSongId = openHandle(ex, bytes.byteLength) >>> 0;
    if (initialSongId === 0) {
      return err(decodeShippedModuleError(readOutSlice(ex)));
    }

    const owner: SongInstanceOwner = {
      exports: ex,
      refCount: 1,
      trapped: false,
      cachedF32: undefined,
      cachedF64: undefined,
    };
    liveOwners.add(owner);
    allLiveOwners.add(owner);

    let songId = initialSongId;
    let cachedWords: CellWords | undefined;
    const MAX_MEASURED_PASS_KEYS = 8;
    const measuredPasses = new Set<string>();

    const recordMeasuredPass = (songIndex: number, sampleRate: number): void => {
      const key = `${String(songIndex)}:${String(sampleRate)}`;
      if (Number.isFinite(sampleRate) && sampleRate > 0 && !measuredPasses.has(key)) {
        if (measuredPasses.size >= MAX_MEASURED_PASS_KEYS) {
          const oldest = measuredPasses.values().next().value;
          if (oldest !== undefined) {
            measuredPasses.delete(oldest);
          }
        }
        measuredPasses.add(key);
        passesMeasuredCount += 1;
        totalPassesMeasuredCount += 1;
      }
    };

    const withSong = <T>(call: (wasm: BoundShippedExports) => T): T =>
      withOwner(owner, songId, 'song', call);

    const measureSongImpl = (
      songIndex: number,
      sampleRate: number,
      snapshotFrames?: number | 'none',
    ): PassFacts =>
      withSong((current) => {
        validateSongIndex(songIndex);
        validateSnapshotFrames(snapshotFrames);
        const status =
          songIndex === 0
            ? current.lt_song_measure(songId, sampleRate) >>> 0
            : current.lt_song_measure_subsong(songId, songIndex, sampleRate) >>> 0;
        if (status !== 1) {
          throw new RangeError(`shipped WebAssembly song measure failed for song ${String(songIndex)}`);
        }
        recordMeasuredPass(songIndex, sampleRate);
        return decodeShippedPassFacts(readOutSlice(current));
      });

    const songSession: SongSession = {
      facts(): Parsed {
        return withSong((current) => {
          if ((current.lt_song_facts(songId) >>> 0) !== 1) {
            throw new Error('shipped WebAssembly song facts failed');
          }
          return decodeShippedParsed(readOutSlice(current));
        });
      },

      words(): CellWords {
        return withSong((current) => {
          if (cachedWords === undefined) {
            if ((current.lt_song_words(songId) >>> 0) !== 1) {
              throw new Error('shipped WebAssembly song words failed');
            }
            cachedWords = decodeShippedCellWords(readOutSlice(current));
          }
          return cloneCellWords(cachedWords);
        });
      },

      songCount(): number {
        return withSong((current) => {
          const count = current.lt_song_count(songId) >>> 0;
          if (count === 0) {
            throw new Error('shipped WebAssembly song count failed');
          }
          return count;
        });
      },

      measure(sampleRate: number, snapshotFrames?: number | 'none'): PassFacts {
        return measureSongImpl(0, sampleRate, snapshotFrames);
      },

      measureSong(songIndex: number, sampleRate: number, snapshotFrames?: number | 'none'): PassFacts {
        return measureSongImpl(songIndex, sampleRate, snapshotFrames);
      },

      engine(engineOptions: EngineOptions): EngineSession {
        const songIndex = engineOptions.song ?? 0;
        const createdId = withSong((current) => {
          if (engineOptions.song !== undefined) validateSongIndex(songIndex);
          validateSnapshotFrames(engineOptions.snapshotFrames);
          const modeTag = engineOptions.mode === 'loop' ? MODE_LOOP : MODE_PASS;
          return engineOptions.song === undefined
            ? current.lt_engine_new(songId, engineOptions.sampleRate, modeTag) >>> 0
            : current.lt_engine_new_subsong(songId, songIndex, engineOptions.sampleRate, modeTag) >>> 0;
        });
        if (createdId === 0) {
          throw new RangeError('failed to construct shipped WebAssembly EngineSession');
        }
        recordMeasuredPass(songIndex, engineOptions.sampleRate);
        owner.refCount += 1;
        let engineId = createdId;

        const withEngine = <T>(call: (wasm: BoundShippedExports) => T): T =>
          withOwner(owner, engineId, 'engine', call);

        const engineSession: EngineSession = {
          view(): EngineView {
            const wasm = liveOwnerExports(owner, engineId, 'engine');
            try {
              if ((wasm.lt_engine_view(engineId) >>> 0) !== 1) {
                throw new Error('shipped WebAssembly engine view failed');
              }
              const viewPtr = wasm.lt_engine_view_ptr(engineId) >>> 0;
              const viewLen = wasm.lt_engine_view_len(engineId) >>> 0;
              if (viewLen < VIEW_HEADER_F64S) {
                throw new Error('shipped WebAssembly engine view buffer truncated');
              }
              const mem = cacheRenderViews
                ? getCachedF64(owner, wasm.memory)
                : new Float64Array(wasm.memory.buffer, viewPtr, viewLen);
              const base = cacheRenderViews ? viewPtr >>> 3 : 0;
              const chCount = mem[base + 11] ?? 0;
              if (viewLen < VIEW_HEADER_F64S + chCount * VIEW_CHANNEL_STRIDE_F64S) {
                throw new Error('shipped WebAssembly engine view channel entries truncated');
              }
              const channels: ChannelView[] = [];
              let at = base + VIEW_HEADER_F64S;
              for (let ch = 0; ch < chCount; ch++) {
                const active = (mem[at] ?? 0) !== 0;
                const instRaw = mem[at + 1] ?? -1;
                const sampRaw = mem[at + 2] ?? -1;
                const position = mem[at + 3] ?? 0;
                const step = mem[at + 4] ?? 0;
                const level = mem[at + 5] ?? 0;
                const pan = mem[at + 6] ?? 0;
                const noteRaw = mem[at + 7] ?? -1;
                const trigRaw = mem[at + 8] ?? -1;
                at += VIEW_CHANNEL_STRIDE_F64S;
                channels.push({
                  active,
                  instrument: instRaw < 0 ? undefined : instRaw,
                  sampleIndex: sampRaw < 0 ? undefined : sampRaw,
                  position,
                  step,
                  level,
                  pan,
                  note: noteRaw < 0 ? undefined : noteRaw,
                  triggeredAt: trigRaw < 0 ? undefined : trigRaw,
                });
              }
              return {
                order: mem[base] ?? 0,
                pattern: mem[base + 1] ?? 0,
                row: mem[base + 2] ?? 0,
                rows: mem[base + 3] ?? 0,
                tick: mem[base + 4] ?? 0,
                speed: mem[base + 5] ?? 0,
                tempo: mem[base + 6] ?? 0,
                globalVolume: mem[base + 7] ?? 0,
                frames: mem[base + 8] ?? 0,
                seconds: mem[base + 9] ?? 0,
                ended: (mem[base + 10] ?? 0) !== 0,
                loopCount: mem[base + 12] ?? 0,
                channels,
              };
            } catch (error: unknown) {
              rethrowOwnerError(owner, error);
            }
          },

          ended(): boolean {
            const wasm = liveOwnerExports(owner, engineId, 'engine');
            try {
              const raw = wasm.lt_engine_ended(engineId) >>> 0;
              if (raw === INVALID_U32) {
                throw new Error('shipped WebAssembly engine ended failed');
              }
              return raw !== 0;
            } catch (error: unknown) {
              rethrowOwnerError(owner, error);
            }
          },

          songFrame(): number {
            return withEngine((wasm) => {
              return wasm.lt_engine_song_frame(engineId);
            });
          },

          loopCount(): number {
            return withEngine((wasm) => {
              return wasm.lt_engine_loop_count(engineId);
            });
          },

          mode(): PlaybackMode {
            return withEngine((wasm) => {
              const raw = wasm.lt_engine_mode(engineId) >>> 0;
              if (raw === MODE_PASS) return 'pass';
              if (raw === MODE_LOOP) return 'loop';
              throw new Error(`unexpected shipped WebAssembly mode tag ${String(raw)}`);
            });
          },

          setMode(mode: PlaybackMode): void {
            return withEngine((wasm) => {
              const tag = mode === 'loop' ? MODE_LOOP : MODE_PASS;
              if ((wasm.lt_engine_set_mode(engineId, tag) >>> 0) !== 1) {
                throw new RangeError(`failed to set shipped WebAssembly engine mode '${mode}'`);
              }
            });
          },

          stereoSeparation(): number {
            return withEngine((wasm) => {
              return wasm.lt_engine_stereo_separation(engineId);
            });
          },

          setStereoSeparation(percent: number): void {
            return withEngine((wasm) => {
              if ((wasm.lt_engine_set_stereo_separation(engineId, percent) >>> 0) !== 1) {
                throw new RangeError(`stereoSeparation must be numeric, got ${String(percent)}`);
              }
            });
          },

          interpolation(): InterpolationMode {
            return withEngine((wasm) => {
              const raw = wasm.lt_engine_interpolation(engineId) >>> 0;
              const mode = INTERPOLATION_MODES[raw];
              if (mode === undefined) {
                throw new Error(`unexpected shipped WebAssembly interpolation tag ${String(raw)}`);
              }
              return mode;
            });
          },

          setInterpolation(mode: InterpolationMode): void {
            return withEngine((wasm) => {
              const tag = INTERPOLATION_MODES.indexOf(mode);
              if (tag < 0) {
                throw new RangeError(`unknown interpolation mode '${String(mode)}'`);
              }
              if ((wasm.lt_engine_set_interpolation(engineId, tag) >>> 0) !== 1) {
                throw new RangeError(`failed to set shipped WebAssembly interpolation mode '${mode}'`);
              }
            });
          },

          modFilter(): ModFilter {
            return withEngine((wasm) => {
              const raw = wasm.lt_engine_mod_filter(engineId) >>> 0;
              const model = MOD_FILTERS[raw];
              if (model === undefined) {
                throw new Error(`unexpected shipped WebAssembly MOD filter tag ${String(raw)}`);
              }
              return model;
            });
          },

          setModFilter(model: ModFilter): void {
            return withEngine((wasm) => {
              const tag = MOD_FILTERS.indexOf(model);
              if (tag < 0) {
                throw new RangeError(`unknown MOD filter '${String(model)}'`);
              }
              if ((wasm.lt_engine_set_mod_filter(engineId, tag) >>> 0) !== 1) {
                throw new RangeError(`failed to set shipped WebAssembly MOD filter '${model}'`);
              }
            });
          },

          gainDb(): number {
            return withEngine((wasm) => {
              return wasm.lt_engine_gain_db(engineId);
            });
          },

          setGainDb(db: number): void {
            return withEngine((wasm) => {
              if ((wasm.lt_engine_set_gain_db(engineId, db) >>> 0) !== 1) {
                throw new RangeError(`gainDb must be numeric, got ${String(db)}`);
              }
            });
          },

          setMuted(channel: number, muted: boolean): void {
            const wasm = liveOwnerExports(owner, engineId, 'engine');
            if (!Number.isInteger(channel) || channel < 0 || channel > INVALID_U32) return;
            try {
              wasm.lt_engine_set_muted(engineId, channel, muted ? 1 : 0);
            } catch (error: unknown) {
              rethrowOwnerError(owner, error);
            }
          },

          seek(order: number, row: number): void {
            const wasm = liveOwnerExports(owner, engineId, 'engine');
            try {
              if ((wasm.lt_engine_seek(engineId, order, row) >>> 0) !== 1) {
                throw new RangeError(`seek requires numeric order and row, got (${String(order)}, ${String(row)})`);
              }
            } catch (error: unknown) {
              rethrowOwnerError(owner, error);
            }
          },

          seekFrame(frame: number): void {
            const wasm = liveOwnerExports(owner, engineId, 'engine');
            try {
              if ((wasm.lt_engine_seek_frame(engineId, frame) >>> 0) !== 1) {
                throw new Error('shipped WebAssembly engine seekFrame failed');
              }
            } catch (error: unknown) {
              rethrowOwnerError(owner, error);
            }
          },

          render(left: Float32Array, right: Float32Array, frames: number, offset: number): void {
            const wasm = liveOwnerExports(owner, engineId, 'engine');
            if (
              !Number.isInteger(frames) ||
              !Number.isInteger(offset) ||
              frames < 0 ||
              offset < 0 ||
              offset + frames > left.length ||
              offset + frames > right.length ||
              frames >= INVALID_U32
            ) {
              throw new RangeError(
                `render of ${String(frames)} frames at ${String(offset)} into outputs of ${String(left.length)} and ${String(right.length)}`,
              );
            }
            if (frames === 0) return;
            const isMonoSlice =
              left === right || (left.buffer === right.buffer && left.byteOffset === right.byteOffset);
            try {
              const rendered = wasm.lt_engine_render(engineId, frames, isMonoSlice ? 1 : 0) >>> 0;
              if (rendered !== frames) {
                throw new RangeError(isMonoSlice ? 'shipped WebAssembly render_mono failed' : 'shipped WebAssembly render failed');
              }
              const mem = cacheRenderViews ? getCachedF32(owner, wasm.memory) : new Float32Array(wasm.memory.buffer);
              const leftSrc = wasm.lt_engine_render_left_ptr(engineId) >>> 2;
              for (let i = 0; i < frames; i++) left[offset + i] = mem[leftSrc + i] ?? 0;
              if (isMonoSlice) return;
              const rightSrc = wasm.lt_engine_render_right_ptr(engineId) >>> 2;
              for (let i = 0; i < frames; i++) right[offset + i] = mem[rightSrc + i] ?? 0;
            } catch (error: unknown) {
              rethrowOwnerError(owner, error);
            }
          },

          free(): void {
            if (engineId === 0) return;
            const id = engineId;
            engineId = 0;
            releaseOwnerHandle(owner, (wasm) => safeWasmFree(wasm.lt_engine_free, id));
          },
        };

        return engineSession;
      },

      free(): void {
        if (songId === 0) return;
        const id = songId;
        songId = 0;
        cachedWords = undefined;
        releaseOwnerHandle(owner, (wasm) => safeWasmFree(wasm.lt_song_free, id));
      },
    };

    return ok(songSession);
  };

  return {
    formatOf(bytes: Uint8Array): ReadFormat | undefined {
      if (bytes.byteLength === 0) return undefined;
      const ex = instantiate();
      stageBytes(ex, bytes);
      const tag = ex.lt_format_of(bytes.byteLength) >>> 0;
      return formatFromShippedTag(tag);
    },

    openSong(bytes: Uint8Array): Result<SongSession, ModuleError> {
      return openSongFromWasm(bytes, (ex, len) => ex.lt_song_open(len));
    },

    openSongWith(bytes: Uint8Array, playAs: PlayAs): Result<SongSession, ModuleError> {
      const tag = PLAY_AS_MODES.indexOf(playAs);
      if (tag < 0) {
        throw new RangeError(`unknown playAs mode '${String(playAs)}'`);
      }
      return openSongFromWasm(bytes, (ex, len) => ex.lt_song_open_with(len, tag));
    },

    liveSessions(): number {
      return sumOwnerLiveSessions(liveOwners) + leakedSessionsCount;
    },

    passesMeasured(): number {
      return passesMeasuredCount;
    },

    liveInstances(): number {
      return liveOwners.size;
    },

    memoryBytes(): number {
      return sumOwnerMemoryBytes(liveOwners);
    },
  };
}

