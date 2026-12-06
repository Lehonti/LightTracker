// Each encoder owns its own WebAssembly.Instance so linear memory drops immediately on free().
import type { FileBytes, StreamEncoder } from './encoder.ts';

type WasmExportFormat = 'wav' | 'flac' | 'mp3';

const FORMAT_TAG: Readonly<Record<WasmExportFormat, number>> = {
  wav: 0,
  flac: 1,
  mp3: 2,
};

type WasmFn1 = (a: number) => number;
type WasmFn2 = (a: number, b: number) => number;

interface BoundEncoderExports {
  readonly memory: WebAssembly.Memory;
  readonly lt_enc_new: WasmFn2;
  readonly lt_enc_in_prepare: WasmFn2;
  readonly lt_enc_in_left_ptr: WasmFn1;
  readonly lt_enc_in_right_ptr: WasmFn1;
  readonly lt_enc_write: WasmFn2;
  readonly lt_enc_finish: WasmFn1;
  readonly lt_enc_head_ptr: WasmFn1;
  readonly lt_enc_head_len: WasmFn1;
  readonly lt_enc_out_ptr: WasmFn1;
  readonly lt_enc_out_len: WasmFn1;
  readonly lt_enc_free: WasmFn1;
}

function bindFn<F>(raw: WebAssembly.Exports, name: string): F {
  const value: unknown = raw[name];
  if (typeof value !== 'function') {
    throw new TypeError(`shipped WebAssembly module missing encoder export '${name}'`);
  }
  return value as F;
}

function bindExports(instance: WebAssembly.Instance): BoundEncoderExports {
  const raw = instance.exports;
  const memory: unknown = raw['memory'];
  if (!(memory instanceof WebAssembly.Memory)) {
    throw new TypeError('shipped WebAssembly module missing exported memory');
  }
  return {
    memory,
    lt_enc_new: bindFn(raw, 'lt_enc_new'),
    lt_enc_in_prepare: bindFn(raw, 'lt_enc_in_prepare'),
    lt_enc_in_left_ptr: bindFn(raw, 'lt_enc_in_left_ptr'),
    lt_enc_in_right_ptr: bindFn(raw, 'lt_enc_in_right_ptr'),
    lt_enc_write: bindFn(raw, 'lt_enc_write'),
    lt_enc_finish: bindFn(raw, 'lt_enc_finish'),
    lt_enc_head_ptr: bindFn(raw, 'lt_enc_head_ptr'),
    lt_enc_head_len: bindFn(raw, 'lt_enc_head_len'),
    lt_enc_out_ptr: bindFn(raw, 'lt_enc_out_ptr'),
    lt_enc_out_len: bindFn(raw, 'lt_enc_out_len'),
    lt_enc_free: bindFn(raw, 'lt_enc_free'),
  };
}

function copyBytes(memory: WebAssembly.Memory, ptr: number, len: number): FileBytes {
  const out = new Uint8Array(new ArrayBuffer(len));
  if (len > 0) out.set(new Uint8Array(memory.buffer, ptr, len));
  return out;
}

function readErrorMessage(ex: BoundEncoderExports, id: number, fallback: string): string {
  const len = ex.lt_enc_out_len(id) >>> 0;
  if (len === 0) return fallback;
  const ptr = ex.lt_enc_out_ptr(id) >>> 0;
  return new TextDecoder().decode(new Uint8Array(ex.memory.buffer, ptr, len));
}

/** Throws RangeError if sampleRate is unsupported by format. */
export function createWasmEncoder(
  module: WebAssembly.Module,
  format: WasmExportFormat,
  sampleRate: number,
): StreamEncoder {
  if (!(module instanceof WebAssembly.Module)) {
    throw new TypeError('createWasmEncoder requires a compiled WebAssembly.Module');
  }
  if (!Number.isInteger(sampleRate) || sampleRate < 1 || sampleRate > 0xffff_ffff) {
    throw new RangeError(`${format} encoder cannot carry sample rate ${String(sampleRate)}`);
  }
  let exports: BoundEncoderExports | undefined = bindExports(new WebAssembly.Instance(module, {}));
  const id = exports.lt_enc_new(FORMAT_TAG[format], sampleRate) >>> 0;
  if (id === 0) {
    exports = undefined;
    throw new RangeError(`${format} encoder cannot carry sample rate ${String(sampleRate)}`);
  }
  let finished = false;

  return {
    write(left: Float32Array, right: Float32Array): FileBytes {
      if (exports === undefined) {
        throw new Error('cannot write to an encoder after it was freed');
      }
      if (finished) {
        throw new Error('cannot write to an encoder after it was finished');
      }
      if (left.length !== right.length) {
        throw new RangeError(
          `left and right channels have different numbers of frames (${String(left.length)} vs ${String(right.length)})`,
        );
      }
      const frames = left.length;
      if (frames === 0) return new Uint8Array(new ArrayBuffer(0));
      if ((exports.lt_enc_in_prepare(id, frames) >>> 0) !== 1) {
        throw new RangeError(`failed to stage ${String(frames)} frames for ${format} encoder`);
      }
      const leftPtr = exports.lt_enc_in_left_ptr(id) >>> 0;
      const rightPtr = exports.lt_enc_in_right_ptr(id) >>> 0;
      new Float32Array(exports.memory.buffer, leftPtr, frames).set(left);
      new Float32Array(exports.memory.buffer, rightPtr, frames).set(right);
      if ((exports.lt_enc_write(id, frames) >>> 0) !== 1) {
        throw new RangeError(readErrorMessage(exports, id, `${format} encoder rejected input frames`));
      }
      const outPtr = exports.lt_enc_out_ptr(id) >>> 0;
      const outLen = exports.lt_enc_out_len(id) >>> 0;
      return copyBytes(exports.memory, outPtr, outLen);
    },

    finish(): { readonly head: FileBytes; readonly tail: FileBytes } {
      if (exports === undefined) {
        throw new Error('encoder finished after it was freed');
      }
      if (finished) {
        throw new Error('encoder finished after it was finished');
      }
      finished = true;
      if ((exports.lt_enc_finish(id) >>> 0) !== 1) {
        throw new Error(readErrorMessage(exports, id, `${format} encoder failed to finish`));
      }
      const head = copyBytes(
        exports.memory,
        exports.lt_enc_head_ptr(id) >>> 0,
        exports.lt_enc_head_len(id) >>> 0,
      );
      const tail = copyBytes(
        exports.memory,
        exports.lt_enc_out_ptr(id) >>> 0,
        exports.lt_enc_out_len(id) >>> 0,
      );
      return { head, tail };
    },

    free(): void {
      const ex = exports;
      if (ex === undefined) return;
      exports = undefined;
      try {
        ex.lt_enc_free(id);
      } catch (error: unknown) {
        if (!(error instanceof WebAssembly.RuntimeError)) throw error;
      }
    },
  };
}
