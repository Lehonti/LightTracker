const SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] as const;

export interface PngSize {
  readonly width: number;
  readonly height: number;
}

export function pngSize(bytes: Uint8Array): PngSize {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (bytes.byteLength < 24 || SIGNATURE.some((byte, index) => bytes[index] !== byte)) throw new Error('not a PNG: no PNG signature');
  // First chunk after 8-byte signature: length(4), type(4), IHDR width/height (BE u32).
  const type = String.fromCharCode(...bytes.subarray(12, 16));
  if (type !== 'IHDR') throw new Error(`not a PNG: the first chunk is '${type}', not IHDR`);
  return { width: view.getUint32(16), height: view.getUint32(20) };
}
