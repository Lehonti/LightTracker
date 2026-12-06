import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { ChannelView, EngineView, PlaybackMode } from '../../web/src/lib/engine/protocol.ts';
import type { ModuleError } from '../../web/src/lib/module.ts';
import { err, ok, type Result } from '../../web/src/lib/result.ts';
import {
  createShippedWasmHost,
  type PassFacts,
  type SongSession,
} from '../../web/src/lib/wasm-host.ts';
import { decodeShippedModuleError, decodeShippedPassFacts } from '../../web/src/lib/wasm-wire.ts';

const WALK_FILE_MAGIC = new Uint8Array([0x4c, 0x54, 0x57, 0x4b, 0x01]);
const CORPUS_RATE = 8_000;
const CORPUS_BLOCK_FRAMES = 8_192;
const IS_HOST_LITTLE_ENDIAN = new Uint8Array(new Uint16Array([1]).buffer)[0] === 1;
const MODE_PASS = 0;
const MODE_LOOP = 1;
const VIEW_HEADER_F64S = 13;
const VIEW_CHANNEL_STRIDE_F64S = 9;

type EngineOptions = Parameters<SongSession['engine']>[0];

interface DigestEngine {
  view(): EngineView;
  ended(): boolean;
  songFrame(): number;
  mode(): PlaybackMode;
  setMode(mode: PlaybackMode): void;
  stereoSeparation(): number;
  setStereoSeparation(percent: number): void;
  setMuted(channel: number, muted: boolean): void;
  seek(order: number, row: number): void;
  seekFrame(frame: number): void;
  render(left: Float32Array, right: Float32Array, frames: number, offset: number): void;
  free(): void;
}

interface DigestSong {
  measure(sampleRate: number): PassFacts;
  engine(options: EngineOptions): DigestEngine;
  free(): void;
}

interface DigestHost {
  openSong(bytes: Uint8Array): Result<DigestSong, ModuleError>;
  liveSessions(): number;
}

function buildDebugImports(module: WebAssembly.Module): WebAssembly.Imports {
  const imports: Record<string, Record<string, WebAssembly.ImportValue>> = {};
  for (const desc of WebAssembly.Module.imports(module)) {
    if (
      desc.kind !== 'function' ||
      desc.module !== './lighttracker_wasm_bg.js' ||
      !desc.name.startsWith('__wbg___wbindgen_throw_')
    ) {
      throw new Error(`unexpected debug WASM import: ${desc.module}.${desc.name} (${desc.kind})`);
    }
    const mod = (imports[desc.module] ??= {});
    mod[desc.name] = (ptr: number, len: number): never => {
      throw new Error(`debug WASM wasm-bindgen throw (ptr=${String(ptr)}, len=${String(len)})`);
    };
  }
  return imports;
}

function createDebugDigestHost(module: WebAssembly.Module): DigestHost {
  const debugImports = buildDebugImports(module);
  let live = 0;

  return {
    liveSessions(): number {
      return live;
    },

    openSong(bytes: Uint8Array): Result<DigestSong, ModuleError> {
      const instance = new WebAssembly.Instance(module, debugImports);
      const ex = instance.exports as unknown as {
        readonly memory: WebAssembly.Memory;
        readonly lt_input_buf_ptr: (len: number) => number;
        readonly lt_out_ptr: () => number;
        readonly lt_out_len: () => number;
        readonly lt_song_open: (len: number) => number;
        readonly lt_song_free: (song: number) => number;
        readonly lt_song_measure: (song: number, rate: number) => number;
        readonly lt_engine_new: (song: number, rate: number, mode: number) => number;
        readonly lt_engine_free: (eng: number) => number;
        readonly lt_engine_render: (eng: number, frames: number, mono: number) => number;
        readonly lt_engine_render_left_ptr: (eng: number) => number;
        readonly lt_engine_render_right_ptr: (eng: number) => number;
        readonly lt_engine_view: (eng: number) => number;
        readonly lt_engine_view_ptr: (eng: number) => number;
        readonly lt_engine_view_len: (eng: number) => number;
        readonly lt_engine_ended: (eng: number) => number;
        readonly lt_engine_song_frame: (eng: number) => number;
        readonly lt_engine_mode: (eng: number) => number;
        readonly lt_engine_set_mode: (eng: number, mode: number) => number;
        readonly lt_engine_stereo_separation: (eng: number) => number;
        readonly lt_engine_set_stereo_separation: (eng: number, percent: number) => number;
        readonly lt_engine_set_muted: (eng: number, channel: number, muted: number) => number;
        readonly lt_engine_seek: (eng: number, order: number, row: number) => number;
        readonly lt_engine_seek_frame: (eng: number, frame: number) => number;
      };
      const inPtr = ex.lt_input_buf_ptr(bytes.byteLength) >>> 0;
      if (bytes.byteLength > 0) {
        new Uint8Array(ex.memory.buffer, inPtr, bytes.byteLength).set(bytes);
      }
      const songId = ex.lt_song_open(bytes.byteLength) >>> 0;
      if (songId === 0) {
        const out = new Uint8Array(ex.memory.buffer, ex.lt_out_ptr() >>> 0, ex.lt_out_len() >>> 0).slice();
        return err(decodeShippedModuleError(out));
      }
      live += 1;
      let songFreed = false;

      return ok({
        measure(sampleRate: number): PassFacts {
          if ((ex.lt_song_measure(songId, sampleRate) >>> 0) !== 1) {
            throw new Error('debug WASM lt_song_measure failed');
          }
          const out = new Uint8Array(ex.memory.buffer, ex.lt_out_ptr() >>> 0, ex.lt_out_len() >>> 0).slice();
          return decodeShippedPassFacts(out);
        },

        engine(options: EngineOptions): DigestEngine {
          const modeTag = options.mode === 'loop' ? MODE_LOOP : MODE_PASS;
          const engId = ex.lt_engine_new(songId, options.sampleRate, modeTag) >>> 0;
          if (engId === 0) throw new Error('debug WASM lt_engine_new failed');
          live += 1;
          let engFreed = false;

          return {
            view(): EngineView {
              if ((ex.lt_engine_view(engId) >>> 0) !== 1) throw new Error('debug WASM lt_engine_view failed');
              const ptr = ex.lt_engine_view_ptr(engId) >>> 0;
              const len = ex.lt_engine_view_len(engId) >>> 0;
              const mem = new Float64Array(ex.memory.buffer, ptr, len);
              const chCount = mem[11] ?? 0;
              const channels: ChannelView[] = [];
              let at = VIEW_HEADER_F64S;
              for (let ch = 0; ch < chCount; ch++) {
                const instRaw = mem[at + 1] ?? -1;
                const sampRaw = mem[at + 2] ?? -1;
                const noteRaw = mem[at + 7] ?? -1;
                const trigRaw = mem[at + 8] ?? -1;
                channels.push({
                  active: (mem[at] ?? 0) !== 0,
                  instrument: instRaw < 0 ? undefined : instRaw,
                  sampleIndex: sampRaw < 0 ? undefined : sampRaw,
                  position: mem[at + 3] ?? 0,
                  step: mem[at + 4] ?? 0,
                  level: mem[at + 5] ?? 0,
                  pan: mem[at + 6] ?? 0,
                  note: noteRaw < 0 ? undefined : noteRaw,
                  triggeredAt: trigRaw < 0 ? undefined : trigRaw,
                });
                at += VIEW_CHANNEL_STRIDE_F64S;
              }
              return {
                order: mem[0] ?? 0,
                pattern: mem[1] ?? 0,
                row: mem[2] ?? 0,
                rows: mem[3] ?? 0,
                tick: mem[4] ?? 0,
                speed: mem[5] ?? 0,
                tempo: mem[6] ?? 0,
                globalVolume: mem[7] ?? 0,
                frames: mem[8] ?? 0,
                seconds: mem[9] ?? 0,
                ended: (mem[10] ?? 0) !== 0,
                loopCount: mem[12] ?? 0,
                channels,
              };
            },
            ended(): boolean {
              return (ex.lt_engine_ended(engId) >>> 0) !== 0;
            },
            songFrame(): number {
              return ex.lt_engine_song_frame(engId);
            },
            mode(): PlaybackMode {
              return (ex.lt_engine_mode(engId) >>> 0) === MODE_LOOP ? 'loop' : 'pass';
            },
            setMode(mode: PlaybackMode): void {
              if ((ex.lt_engine_set_mode(engId, mode === 'loop' ? MODE_LOOP : MODE_PASS) >>> 0) !== 1) {
                throw new Error('debug WASM lt_engine_set_mode failed');
              }
            },
            stereoSeparation(): number {
              return ex.lt_engine_stereo_separation(engId);
            },
            setStereoSeparation(percent: number): void {
              if ((ex.lt_engine_set_stereo_separation(engId, percent) >>> 0) !== 1) {
                throw new Error('debug WASM lt_engine_set_stereo_separation failed');
              }
            },
            setMuted(channel: number, muted: boolean): void {
              ex.lt_engine_set_muted(engId, channel, muted ? 1 : 0);
            },
            seek(order: number, row: number): void {
              if ((ex.lt_engine_seek(engId, order, row) >>> 0) !== 1) {
                throw new Error('debug WASM lt_engine_seek failed');
              }
            },
            seekFrame(frame: number): void {
              if ((ex.lt_engine_seek_frame(engId, frame) >>> 0) !== 1) {
                throw new Error('debug WASM lt_engine_seek_frame failed');
              }
            },
            render(left: Float32Array, right: Float32Array, frames: number, offset: number): void {
              if (frames === 0) return;
              const isMono =
                left === right || (left.buffer === right.buffer && left.byteOffset === right.byteOffset);
              if ((ex.lt_engine_render(engId, frames, isMono ? 1 : 0) >>> 0) !== frames) {
                throw new Error('debug WASM lt_engine_render failed');
              }
              const mem = new Float32Array(ex.memory.buffer);
              const leftSrc = ex.lt_engine_render_left_ptr(engId) >>> 2;
              for (let i = 0; i < frames; i++) left[offset + i] = mem[leftSrc + i] ?? 0;
              if (isMono) return;
              const rightSrc = ex.lt_engine_render_right_ptr(engId) >>> 2;
              for (let i = 0; i < frames; i++) right[offset + i] = mem[rightSrc + i] ?? 0;
            },
            free(): void {
              if (engFreed) return;
              engFreed = true;
              ex.lt_engine_free(engId);
              live -= 1;
            },
          };
        },

        free(): void {
          if (songFreed) return;
          songFreed = true;
          ex.lt_song_free(songId);
          live -= 1;
        },
      });
    },
  };
}

function hashEngineStateAndView(h: ReturnType<typeof createHash>, eng: DigestEngine): void {
  const view = eng.view();
  const chCount = view.channels.length;
  const stepBuf = new ArrayBuffer(18 + 81 + chCount * 65);
  const dv = new DataView(stepBuf);
  let p = 0;

  dv.setFloat64(p, eng.songFrame(), true);
  p += 8;
  dv.setUint8(p, eng.ended() ? 1 : 0);
  p += 1;
  dv.setUint8(p, eng.mode() === 'loop' ? 0 : 1);
  p += 1;
  dv.setFloat64(p, eng.stereoSeparation(), true);
  p += 8;

  dv.setFloat64(p, view.order, true);
  p += 8;
  dv.setFloat64(p, view.pattern, true);
  p += 8;
  dv.setFloat64(p, view.row, true);
  p += 8;
  dv.setFloat64(p, view.rows, true);
  p += 8;
  dv.setFloat64(p, view.tick, true);
  p += 8;
  dv.setFloat64(p, view.speed, true);
  p += 8;
  dv.setFloat64(p, view.tempo, true);
  p += 8;
  dv.setFloat64(p, view.globalVolume, true);
  p += 8;
  dv.setFloat64(p, view.frames, true);
  p += 8;
  dv.setFloat64(p, view.seconds, true);
  p += 8;
  dv.setUint8(p, view.ended ? 1 : 0);
  p += 1;

  for (const ch of view.channels) {
    dv.setUint8(p, ch.active ? 1 : 0);
    p += 1;
    dv.setFloat64(p, ch.instrument ?? -1, true);
    p += 8;
    dv.setFloat64(p, ch.sampleIndex ?? -1, true);
    p += 8;
    dv.setFloat64(p, ch.position, true);
    p += 8;
    dv.setFloat64(p, ch.step, true);
    p += 8;
    dv.setFloat64(p, ch.level, true);
    p += 8;
    dv.setFloat64(p, ch.pan, true);
    p += 8;
    dv.setFloat64(p, ch.note ?? -1, true);
    p += 8;
    dv.setFloat64(p, ch.triggeredAt ?? -1, true);
    p += 8;
  }

  h.update(new Uint8Array(stepBuf, 0, p));
}

function hashF32SliceLe(
  h: ReturnType<typeof createHash>,
  samples: Float32Array,
  offset: number,
  count: number,
): void {
  if (count === 0) return;
  if (IS_HOST_LITTLE_ENDIAN) {
    h.update(new Uint8Array(samples.buffer, samples.byteOffset + offset * 4, count * 4));
    return;
  }
  const tmp = new ArrayBuffer(count * 4);
  const dv = new DataView(tmp);
  for (let i = 0; i < count; i++) {
    dv.setFloat32(i * 4, samples[offset + i] ?? 0, true);
  }
  h.update(new Uint8Array(tmp));
}

function pushU32Le(h: ReturnType<typeof createHash>, value: number): void {
  const b = new ArrayBuffer(4);
  new DataView(b).setUint32(0, value >>> 0, true);
  h.update(new Uint8Array(b));
}

function pushF64ArrayLe(h: ReturnType<typeof createHash>, values: readonly number[] | Float64Array): void {
  const b = new ArrayBuffer(values.length * 8);
  const dv = new DataView(b);
  for (let i = 0; i < values.length; i++) {
    dv.setFloat64(i * 8, values[i] ?? 0, true);
  }
  h.update(new Uint8Array(b));
}

function main(): void {
  const buildKind = process.argv[2];
  const repoRoot = process.argv[3];
  if ((buildKind !== 'debug' && buildKind !== 'release') || repoRoot === undefined) {
    throw new Error('usage: node test/support/wasm-digests-runner.ts <debug|release> <repoRoot>');
  }

  const wasmDir = join(repoRoot, buildKind === 'debug' ? 'target/wasm-shipped-debug' : 'target/wasm-shipped');
  const wasmBytes = readFileSync(join(wasmDir, 'lighttracker_wasm_bg.wasm'));
  const wasmModule = new WebAssembly.Module(wasmBytes);
  const host: DigestHost =
    buildKind === 'debug'
      ? createDebugDigestHost(wasmModule)
      : createShippedWasmHost(wasmModule, { cacheRenderViews: false });

  const corpusDir = join(repoRoot, 'target/corpus');
  const names = readdirSync(corpusDir, { withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => entry.name)
    .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const lines: string[] = [];

  let left = new Float32Array(CORPUS_BLOCK_FRAMES);
  let right = new Float32Array(CORPUS_BLOCK_FRAMES);

  for (const name of names) {
    const bytes = new Uint8Array(readFileSync(join(corpusDir, name)));
    const opened = host.openSong(bytes);
    if (!opened.ok) {
      throw new Error(`corpus ${name}: openSong failed (${opened.error.kind})`);
    }
    const song = opened.value;
    try {
      const pass = song.measure(CORPUS_RATE);
      const eng = song.engine({ sampleRate: CORPUS_RATE, mode: 'pass' });
      try {
        const h = createHash('sha256');
        const maxBlocks = Math.ceil(pass.frames / CORPUS_BLOCK_FRAMES) + 16;
        let blocks = 0;
        while (!eng.ended()) {
          left.fill(0, 0, CORPUS_BLOCK_FRAMES);
          right.fill(0, 0, CORPUS_BLOCK_FRAMES);
          eng.render(left, right, CORPUS_BLOCK_FRAMES, 0);
          hashF32SliceLe(h, left, 0, CORPUS_BLOCK_FRAMES);
          hashF32SliceLe(h, right, 0, CORPUS_BLOCK_FRAMES);
          blocks += 1;
          if (blocks > maxBlocks) {
            throw new Error(`corpus ${name}: did not reach ended()`);
          }
        }
        hashEngineStateAndView(h, eng);
        lines.push(`corpus ${name} ${h.digest('hex')}`);
      } finally {
        eng.free();
      }
    } finally {
      song.free();
    }
  }

  const walkBuf = readFileSync(join(repoRoot, 'target/playback-walks.bin'));
  const dv = new DataView(walkBuf.buffer, walkBuf.byteOffset, walkBuf.byteLength);
  for (let i = 0; i < WALK_FILE_MAGIC.length; i++) {
    if (walkBuf[i] !== WALK_FILE_MAGIC[i]) {
      throw new Error('unexpected walk file magic');
    }
  }
  let at = 5;
  const walkCount = dv.getUint32(at, true);
  at += 4;

  for (let idx = 0; idx < walkCount; idx++) {
    const sampleRate = dv.getFloat64(at, true);
    at += 8;
    const initialModeTag = dv.getUint8(at);
    at += 1;
    let initialMode: PlaybackMode;
    if (initialModeTag === 0) {
      initialMode = 'loop';
    } else if (initialModeTag === 1) {
      initialMode = 'pass';
    } else {
      throw new Error(`walk ${String(idx)}: invalid initialMode tag ${String(initialModeTag)}`);
    }
    at += 1; // hasMixerPp
    const modLen = dv.getUint32(at, true);
    at += 4;
    const modBytes = new Uint8Array(walkBuf.buffer, walkBuf.byteOffset + at, modLen);
    at += modLen;
    const opsLen = dv.getUint32(at, true);
    at += 4;
    const ops: { readonly opKind: number; readonly argA: number; readonly argB: number }[] = [];
    for (let o = 0; o < opsLen; o++) {
      const opKind = dv.getUint8(at);
      at += 1;
      const argA = dv.getFloat64(at, true);
      at += 8;
      const argB = dv.getFloat64(at, true);
      at += 8;
      ops.push({ opKind, argA, argB });
    }
    const expectedHex = Buffer.from(walkBuf.subarray(at, at + 32)).toString('hex');
    at += 32;

    const opened = host.openSong(modBytes);
    if (!opened.ok) {
      throw new Error(`walk ${String(idx)}: openSong failed (${opened.error.kind})`);
    }
    const song = opened.value;
    try {
      const pass = song.measure(sampleRate);
      const starts = Float64Array.from(pass.orderStarts, (value) => (value === undefined ? -1 : value));
      const eng = song.engine({ sampleRate, mode: initialMode });
      try {
        const h = createHash('sha256');
        const header = new ArrayBuffer(28);
        const hdv = new DataView(header);
        hdv.setFloat64(0, pass.sampleRate, true);
        hdv.setFloat64(8, pass.frames, true);
        hdv.setFloat64(16, pass.seconds, true);
        hdv.setUint32(24, pass.rows.length >>> 0, true);
        h.update(new Uint8Array(header));
        pushF64ArrayLe(h, pass.rows);
        pushU32Le(h, pass.orders.length);
        pushF64ArrayLe(h, pass.orders);
        pushU32Le(h, pass.snapshotFrames.length);
        pushF64ArrayLe(h, pass.snapshotFrames);
        pushU32Le(h, starts.length);
        pushF64ArrayLe(h, starts);

        for (const op of ops) {
          switch (op.opKind) {
            case 0: {
              const frames = Math.trunc(op.argA);
              const offset = Math.trunc(op.argB);
              const end = offset + frames;
              if (end > left.length) {
                left = new Float32Array(end);
                right = new Float32Array(end);
              }
              left.fill(0, 0, end);
              right.fill(0, 0, end);
              eng.render(left, right, frames, offset);
              hashF32SliceLe(h, left, offset, frames);
              hashF32SliceLe(h, right, offset, frames);
              break;
            }
            case 1: {
              const frames = Math.trunc(op.argA);
              const offset = Math.trunc(op.argB);
              const end = offset + frames;
              if (end > left.length) {
                left = new Float32Array(end);
                right = new Float32Array(end);
              }
              left.fill(0, 0, end);
              eng.render(left, left, frames, offset);
              hashF32SliceLe(h, left, offset, frames);
              break;
            }
            case 2:
              eng.seek(op.argA, op.argB);
              break;
            case 3:
              eng.seekFrame(op.argA);
              break;
            case 4:
              if (Number.isFinite(op.argA) && op.argA >= 0) {
                eng.setMuted(Math.trunc(op.argA), op.argB !== 0);
              }
              break;
            case 5:
              eng.setMode(op.argA === 0 ? 'loop' : 'pass');
              break;
            case 6:
              eng.setStereoSeparation(op.argA);
              break;
            default:
              throw new Error(`walk ${String(idx)}: unknown opKind ${String(op.opKind)}`);
          }
          hashEngineStateAndView(h, eng);
        }

        const actualHex = h.digest('hex');
        if (actualHex !== expectedHex) {
          throw new Error(`walk ${String(idx).padStart(4, '0')}: expected ${expectedHex}, got ${actualHex}`);
        }
        lines.push(`walk ${String(idx).padStart(4, '0')} ${actualHex}`);
      } finally {
        eng.free();
      }
    } finally {
      song.free();
    }
  }

  if (at !== walkBuf.byteLength) {
    throw new Error(`trailing bytes in playback-walks.bin: consumed ${String(at)} of ${String(walkBuf.byteLength)}`);
  }
  if (host.liveSessions() !== 0) {
    throw new Error(`wasm-digests-runner leaked ${String(host.liveSessions())} live session(s)`);
  }

  process.stdout.write(`${lines.join('\n')}\n`);
}

main();
