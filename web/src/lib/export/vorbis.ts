// Adapter for wasm/ogg.wasm from wasm-media-encoders 0.7.0 (MIT; libvorbis/libogg BSD-3-Clause).
// Only the .wasm binary is used: the package's JS bundle inlines LAME (LGPL) and must never be imported.
import type { FileBytes, StreamEncoder } from './encoder.ts';

// Parameter struct layout is specific to this build.
const EXPECTED_VERSION = 'wasm-media-encoders-0.7.0';
const EXPECTED_MIME_TYPE = 'audio/ogg';
// Build's -1..10 VBR scale (divided by 10 internally for libvorbis).
const QUALITY = 10;
// Fixed Ogg serial for deterministic output.
const SERIAL = 0x4c54;
// Fixed submission slice: libvorbis fits start-of-stream extrapolation at 2048 frames, so varying write sizes alter the first packet.
const SUBMIT_FRAMES = 4096;
const MAX_STRING_BYTES = 64;

type WasmFunction = (...args: number[]) => unknown;

interface OggWasm {
  readonly memory: WebAssembly.Memory;
  readonly initialize: WasmFunction;
  readonly version: WasmFunction;
  readonly mimeType: WasmFunction;
  readonly malloc: WasmFunction;
  readonly free: WasmFunction;
  readonly init: WasmFunction;
  readonly getPcm: WasmFunction;
  readonly encode: WasmFunction;
  readonly flush: WasmFunction;
  readonly outputBuffer: WasmFunction;
  readonly release: WasmFunction;
}

function parseExports(exports: WebAssembly.Exports): OggWasm {
  const memory = exports['memory'];
  if (!(memory instanceof WebAssembly.Memory)) throw new Error('ogg.wasm exports no memory');
  const exported = (name: string, arity: number): WasmFunction => {
    const value = exports[name];
    if (typeof value !== 'function' || value.length !== arity) throw new Error(`ogg.wasm lacks the function ${name}/${arity}`);
    return value as WasmFunction;
  };
  return {
    memory,
    initialize: exported('_initialize', 0),
    version: exported('version', 0),
    mimeType: exported('mime_type', 0),
    malloc: exported('malloc', 1),
    free: exported('free', 1),
    init: exported('enc_init', 1),
    getPcm: exported('enc_get_pcm', 2),
    encode: exported('enc_encode', 2),
    flush: exported('enc_flush', 1),
    outputBuffer: exported('enc_get_out_buf', 1),
    release: exported('enc_free', 1),
  };
}

function integer(value: unknown, what: string): number {
  if (typeof value !== 'number' || !Number.isInteger(value)) throw new Error(`ogg.wasm ${what} returned ${String(value)}`);
  return value;
}

function readString(memory: WebAssembly.Memory, pointer: number): string {
  const bytes = new Uint8Array(memory.buffer, pointer, Math.min(MAX_STRING_BYTES, memory.buffer.byteLength - pointer));
  const end = bytes.indexOf(0);
  if (end < 0) throw new Error(`ogg.wasm string at ${pointer} has no terminator within ${MAX_STRING_BYTES} bytes`);
  return String.fromCharCode(...bytes.subarray(0, end));
}

/** Quality-10 Ogg Vorbis encoder; throws RangeError if sampleRate is outside libvorbis's range (1..200000 Hz). */
export function createVorbisEncoder(module: WebAssembly.Module, sampleRate: number): StreamEncoder {
  if (!Number.isInteger(sampleRate) || sampleRate < 1) throw new RangeError(`Vorbis sample rate ${sampleRate} is not a positive integer`);
  const instance = new WebAssembly.Instance(module, {
    // Views of wasm.memory are created fresh per call, so memory growth needs no handler.
    env: { emscripten_notify_memory_growth: (): void => undefined },
    wasi_snapshot_preview1: {
      proc_exit: (code: number): never => {
        throw new Error(`ogg.wasm exited with code ${code}`);
      },
    },
  });
  const wasm = parseExports(instance.exports);
  wasm.initialize();
  const version = readString(wasm.memory, integer(wasm.version(), 'version'));
  const mimeType = readString(wasm.memory, integer(wasm.mimeType(), 'mime_type'));
  if (version !== EXPECTED_VERSION || mimeType !== EXPECTED_MIME_TYPE)
    throw new Error(`ogg.wasm is ${version} for ${mimeType}; this adapter speaks to ${EXPECTED_VERSION} for ${EXPECTED_MIME_TYPE}`);

  const parameters = integer(wasm.malloc(16), 'malloc');
  if (parameters === 0) throw new Error('ogg.wasm could not allocate the encoder parameters');
  const view = new DataView(wasm.memory.buffer, parameters, 16);
  view.setUint32(0, 2, true); // channels
  view.setUint32(4, sampleRate, true);
  view.setFloat32(8, QUALITY, true);
  view.setInt32(12, SERIAL, true);
  const encoder = integer(wasm.init(parameters), 'enc_init');
  wasm.free(parameters);
  if (encoder === 0) throw new RangeError(`libvorbis has no setup for ${sampleRate} Hz`);
  // Drop reference in free() so WASM linear memory can be GC'd.
  let live: OggWasm | undefined = wasm;
  const alive = (): OggWasm => {
    if (live === undefined) throw new Error('Vorbis encoder used after free');
    return live;
  };

  const stagedLeft = new Float32Array(SUBMIT_FRAMES);
  const stagedRight = new Float32Array(SUBMIT_FRAMES);
  let staged = 0;
  let output = new Uint8Array(1 << 16);
  let outputBytes = 0;
  // 'failed': poison instance after any WASM error so it is never called again.
  let phase: 'open' | 'finished' | 'failed' | 'freed' = 'open';

  function collect(produced: number, what: string): void {
    if (produced < 0) throw new Error(`libvorbis ${what} failed with ${produced}`);
    if (produced === 0) return;
    if (outputBytes + produced > output.length) {
      const grown = new Uint8Array(Math.max(output.length * 2, outputBytes + produced));
      grown.set(output.subarray(0, outputBytes));
      output = grown;
    }
    const pointer = integer(alive().outputBuffer(encoder), 'enc_get_out_buf');
    output.set(new Uint8Array(alive().memory.buffer, pointer, produced), outputBytes);
    outputBytes += produced;
  }

  function submit(frames: number): void {
    const ogg = alive();
    const channels = integer(ogg.getPcm(encoder, frames), 'enc_get_pcm');
    if (channels === 0) throw new Error('libvorbis could not buffer the frames');
    // Re-acquire memory.buffer views after getPcm in case WASM memory grew.
    const pointers = new Uint32Array(ogg.memory.buffer, channels, 2);
    const full = frames === SUBMIT_FRAMES;
    new Float32Array(ogg.memory.buffer, pointers[0], frames).set(full ? stagedLeft : stagedLeft.subarray(0, frames));
    new Float32Array(ogg.memory.buffer, pointers[1], frames).set(full ? stagedRight : stagedRight.subarray(0, frames));
    collect(integer(ogg.encode(encoder, frames), 'enc_encode'), 'enc_encode');
  }

  function take(): FileBytes {
    const out = output.slice(0, outputBytes);
    outputBytes = 0;
    return out;
  }

  return {
    write(left: Float32Array, right: Float32Array): FileBytes {
      if (phase !== 'open') throw new Error(`Vorbis encoder written after it was ${phase}`);
      if (left.length !== right.length) throw new RangeError(`channels differ in length: ${left.length} and ${right.length}`);
      for (let i = 0; i < left.length; i += 1) {
        if (!Number.isFinite(left[i] ?? 0) || !Number.isFinite(right[i] ?? 0)) throw new RangeError(`frame ${i} is not finite`);
      }
      try {
        for (let from = 0; from < left.length; from += 1) {
          stagedLeft[staged] = left[from] ?? 0;
          stagedRight[staged] = right[from] ?? 0;
          staged += 1;
          if (staged === SUBMIT_FRAMES) {
            submit(SUBMIT_FRAMES);
            staged = 0;
          }
        }
        return take();
      } catch (error) {
        phase = 'failed';
        throw error;
      }
    },

    finish(): { readonly head: FileBytes; readonly tail: FileBytes } {
      if (phase !== 'open') throw new Error(`Vorbis encoder finished after it was ${phase}`);
      try {
        if (staged > 0) submit(staged);
        staged = 0;
        collect(integer(alive().flush(encoder), 'enc_flush'), 'enc_flush');
        phase = 'finished';
        return { head: new Uint8Array(0), tail: take() };
      } catch (error) {
        phase = 'failed';
        throw error;
      }
    },

    free(): void {
      if (phase === 'open' || phase === 'finished') live?.release(encoder);
      live = undefined;
      phase = 'freed';
      output = new Uint8Array(0);
    },
  };
}
