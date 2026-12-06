/** Non-shared ArrayBuffer view so Blob construction avoids copying. */
export type FileBytes = Uint8Array<ArrayBuffer>;

export interface StreamEncoder {
  /** Consumes stereo frames in [-1, 1]; returns any completed bytes. */
  write(left: Float32Array, right: Float32Array): FileBytes;
  /** Ends the stream; output is [head, ...writeBytes, tail]. Call once. */
  finish(): { readonly head: FileBytes; readonly tail: FileBytes };
  /** Releases native/WASM memory; idempotent. */
  free(): void;
}
