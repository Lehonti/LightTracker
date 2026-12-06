// Uncompressed (STORE) UTF-8 ZIP builder with ZIP64 records (APPNOTE 6.3.10) assembled as zero-copy Blob parts.
import type { FileBytes, StreamEncoder } from './encoder.ts';

const ZIP_MIME_TYPE = 'application/zip';

// CRC-32 polynomial 0xEDB88320 (reflected, ZIP/zlib).
const CRC_TABLE = new Uint32Array(256);
for (let byte = 0; byte < 256; byte += 1) {
  let crc = byte;
  for (let bit = 0; bit < 8; bit += 1) crc = (crc & 1) !== 0 ? (crc >>> 1) ^ 0xedb88320 : crc >>> 1;
  CRC_TABLE[byte] = crc;
}

/** Incremental CRC-32 (pass crc=0 initially); allocation-free. */
export function crc32(bytes: Uint8Array, crc: number): number {
  let register = ~crc;
  for (let at = 0; at < bytes.length; at += 1) register = (register >>> 8) ^ (CRC_TABLE[(register ^ (bytes[at] ?? 0)) & 0xff] ?? 0);
  return ~register >>> 0;
}

function gf2Times(matrix: Uint32Array, vector: number): number {
  let sum = 0;
  for (let row = 0, rest = vector >>> 0; rest !== 0; row += 1, rest >>>= 1) {
    if ((rest & 1) !== 0) sum ^= matrix[row] ?? 0;
  }
  return sum >>> 0;
}

function gf2Square(square: Uint32Array, matrix: Uint32Array): void {
  for (let row = 0; row < 32; row += 1) square[row] = gf2Times(matrix, matrix[row] ?? 0);
}

/** Combines CRC-32(A) and CRC-32(B) into CRC-32(A || B) in O(log secondLength) (zlib crc32_combine). */
export function crc32Combine(first: number, second: number, secondLength: number): number {
  if (!Number.isSafeInteger(secondLength) || secondLength < 0) throw new RangeError(`a length of ${secondLength} bytes`);
  if (secondLength === 0) return first >>> 0;
  const even = new Uint32Array(32);
  const odd = new Uint32Array(32);
  // GF(2) operator for 1 zero bit (poly + 1-bit shift), squared to 2, 4, then 8 bits (1 byte).
  odd[0] = 0xedb88320;
  for (let row = 1; row < 32; row += 1) odd[row] = 1 << (row - 1);
  gf2Square(even, odd);
  gf2Square(odd, even);
  let crc = first >>> 0;
  // Halve by division, not bit-shift, because secondLength may exceed 2^32.
  for (let length = secondLength; length > 0; ) {
    gf2Square(even, odd);
    if (length % 2 === 1) crc = gf2Times(even, crc);
    length = Math.floor(length / 2);
    if (length === 0) break;
    gf2Square(odd, even);
    if (length % 2 === 1) crc = gf2Times(odd, crc);
    length = Math.floor(length / 2);
  }
  return (crc ^ second) >>> 0;
}

/** Wraps an encoder to compute full-file CRC-32 via crc32Combine; crc() throws before finish(). */
export function checksummed(encoder: StreamEncoder): { readonly encoder: StreamEncoder; readonly crc: () => number } {
  let body = 0;
  let bodyBytes = 0;
  let whole: number | undefined;
  return {
    encoder: {
      write(left: Float32Array, right: Float32Array): FileBytes {
        const bytes = encoder.write(left, right);
        body = crc32(bytes, body);
        bodyBytes += bytes.length;
        return bytes;
      },
      finish(): { readonly head: FileBytes; readonly tail: FileBytes } {
        const ends = encoder.finish();
        whole = crc32Combine(crc32Combine(crc32(ends.head, 0), body, bodyBytes), crc32(ends.tail, 0), ends.tail.length);
        return ends;
      },
      free(): void {
        encoder.free();
      },
    },
    crc(): number {
      if (whole === undefined) throw new Error("a file's CRC is known once its encoder has finished");
      return whole;
    },
  };
}

// MS-DOS local time (year 1980..2107, month 1..12, day 1..31, 2s resolution).
interface ZipTime {
  readonly year: number;
  readonly month: number;
  readonly day: number;
  readonly hours: number;
  readonly minutes: number;
  readonly seconds: number;
}

const FIRST_DOS_TIME: ZipTime = { year: 1980, month: 1, day: 1, hours: 0, minutes: 0, seconds: 0 };
const LAST_DOS_TIME: ZipTime = { year: 2107, month: 12, day: 31, hours: 23, minutes: 59, seconds: 58 };

/** Local-time MS-DOS timestamp, clamped to 1980..2107. */
export function zipTimeOf(date: Date): ZipTime {
  const year = date.getFullYear();
  if (year < FIRST_DOS_TIME.year) return FIRST_DOS_TIME;
  if (year > LAST_DOS_TIME.year) return LAST_DOS_TIME;
  return { year, month: date.getMonth() + 1, day: date.getDate(), hours: date.getHours(), minutes: date.getMinutes(), seconds: date.getSeconds() };
}

function checkedTime(time: ZipTime): ZipTime {
  const fields = [
    ['year', time.year, 1980, 2107],
    ['month', time.month, 1, 12],
    ['day', time.day, 1, 31],
    ['hours', time.hours, 0, 23],
    ['minutes', time.minutes, 0, 59],
    ['seconds', time.seconds, 0, 59],
  ] as const;
  for (const [name, value, low, high] of fields) {
    if (!Number.isInteger(value) || value < low || value > high) throw new RangeError(`a ZIP time's ${name} of ${value} is not in [${low}, ${high}]`);
  }
  return time;
}

const LOCAL_HEADER = 0x04034b50;
const CENTRAL_HEADER = 0x02014b50;
const ZIP64_END = 0x06064b50;
const ZIP64_LOCATOR = 0x07064b50;
const END = 0x06054b50;
const LOCAL_HEADER_BYTES = 30;
const CENTRAL_HEADER_BYTES = 46;
// Includes leading 12 bytes (signature + size field).
const ZIP64_END_BYTES = 56;
const ZIP64_LOCATOR_BYTES = 20;
const END_BYTES = 22;
const ZIP64_EXTRA = 0x0001;
const EXTRA_HEADER_BYTES = 4;
// General purpose bit 11: UTF-8 filename.
const UTF8_NAME = 0x0800;
const STORED = 0;
// Version needed/made-by (MS-DOS host = 0): 2.0 classic, 4.5 ZIP64.
const VERSION = 20;
const VERSION_ZIP64 = 45;
// Classic field sentinels (>= triggers ZIP64).
const MAX_16 = 0xffff;
const MAX_32 = 0xffffffff;

const UTF8 = new TextEncoder();

// Little-endian safe integer up to 53 bits (avoids 32-bit JS shift truncation).
function setUint64(view: DataView, at: number, value: number): void {
  view.setUint32(at, value % 2 ** 32, true);
  view.setUint32(at + 4, Math.floor(value / 2 ** 32), true);
}

interface Added {
  readonly name: Uint8Array;
  readonly crc: number;
  readonly size: number;
  readonly offset: number;
}

/** Emits ZIP local headers (add) and central directory + EOCD/ZIP64 tail (end) without buffering file bytes. */
export class ZipWriter {
  readonly #time: number;
  readonly #date: number;
  readonly #added: Added[] = [];
  #offset = 0;
  #ended = false;

  constructor(modified: ZipTime) {
    const { year, month, day, hours, minutes, seconds } = checkedTime(modified);
    this.#time = (hours << 11) | (minutes << 5) | (seconds >>> 1);
    this.#date = ((year - 1980) << 9) | (month << 5) | day;
  }

  /** Returns the local header for the next entry; throws if already ended or args out of range. */
  add(name: string, crc: number, size: number): FileBytes {
    if (this.#ended) throw new Error('a file added to a ZIP after its end');
    if (!Number.isInteger(crc) || crc < 0 || crc > MAX_32) throw new RangeError(`a CRC-32 of ${crc}`);
    if (!Number.isSafeInteger(size) || size < 0) throw new RangeError(`a file of ${size} bytes`);
    const encoded = UTF8.encode(name);
    if (encoded.length === 0 || encoded.length > MAX_16) throw new RangeError(`a file name of ${encoded.length} bytes`);
    // Local header ZIP64 extra must include both sizes or neither (APPNOTE 4.5.3).
    const zip64 = size >= MAX_32;
    const extraBytes = zip64 ? EXTRA_HEADER_BYTES + 16 : 0;
    const header = new Uint8Array(LOCAL_HEADER_BYTES + encoded.length + extraBytes);
    const view = new DataView(header.buffer);
    view.setUint32(0, LOCAL_HEADER, true);
    view.setUint16(4, zip64 ? VERSION_ZIP64 : VERSION, true);
    view.setUint16(6, UTF8_NAME, true);
    view.setUint16(8, STORED, true);
    view.setUint16(10, this.#time, true);
    view.setUint16(12, this.#date, true);
    view.setUint32(14, crc, true);
    view.setUint32(18, zip64 ? MAX_32 : size, true); // compressed
    view.setUint32(22, zip64 ? MAX_32 : size, true); // uncompressed
    view.setUint16(26, encoded.length, true);
    view.setUint16(28, extraBytes, true);
    header.set(encoded, LOCAL_HEADER_BYTES);
    if (zip64) {
      const at = LOCAL_HEADER_BYTES + encoded.length;
      view.setUint16(at, ZIP64_EXTRA, true);
      view.setUint16(at + 2, 16, true);
      setUint64(view, at + 4, size); // uncompressed (reversed vs local header)
      setUint64(view, at + 12, size); // compressed
    }
    this.#added.push({ name: encoded, crc, size, offset: this.#offset });
    this.#offset += header.length + size;
    return header;
  }

  /** Returns central directory + ZIP64/EOCD tail. Call once. */
  end(): FileBytes {
    if (this.#ended) throw new Error('a ZIP ended twice');
    this.#ended = true;
    const entries = this.#added.map((file) => this.#central(file));
    const directoryStart = this.#offset;
    const directoryBytes = entries.reduce((sum, entry) => sum + entry.length, 0);
    const count = entries.length;
    const zip64 = count >= MAX_16 || directoryBytes >= MAX_32 || directoryStart >= MAX_32;
    const tail = new Uint8Array((zip64 ? ZIP64_END_BYTES + ZIP64_LOCATOR_BYTES : 0) + END_BYTES);
    const view = new DataView(tail.buffer);
    let at = 0;
    if (zip64) {
      view.setUint32(0, ZIP64_END, true);
      setUint64(view, 4, ZIP64_END_BYTES - 12); // excludes signature and this 8-byte size field (APPNOTE 4.3.14.1)
      view.setUint16(12, VERSION_ZIP64, true); // made by
      view.setUint16(14, VERSION_ZIP64, true); // needed
      view.setUint32(16, 0, true); // disk
      view.setUint32(20, 0, true); // cd start disk
      setUint64(view, 24, count);
      setUint64(view, 32, count);
      setUint64(view, 40, directoryBytes);
      setUint64(view, 48, directoryStart);
      view.setUint32(56, ZIP64_LOCATOR, true);
      view.setUint32(60, 0, true); // zip64 eocd disk
      setUint64(view, 64, directoryStart + directoryBytes);
      view.setUint32(72, 1, true); // total disks
      at = ZIP64_END_BYTES + ZIP64_LOCATOR_BYTES;
    }
    view.setUint32(at, END, true);
    view.setUint16(at + 4, 0, true); // disk
    view.setUint16(at + 6, 0, true); // cd start disk
    view.setUint16(at + 8, Math.min(count, MAX_16), true);
    view.setUint16(at + 10, Math.min(count, MAX_16), true);
    view.setUint32(at + 12, Math.min(directoryBytes, MAX_32), true);
    view.setUint32(at + 16, Math.min(directoryStart, MAX_32), true);
    view.setUint16(at + 20, 0, true); // comment len
    const out = new Uint8Array(directoryBytes + tail.length);
    let written = 0;
    for (const entry of entries) {
      out.set(entry, written);
      written += entry.length;
    }
    out.set(tail, written);
    return out;
  }

  // Central header ZIP64 extra carries only overflowing fields in fixed order: uncompressed, compressed, offset (APPNOTE 4.5.3).
  #central({ name, crc, size, offset }: Added): Uint8Array {
    const wideSize = size >= MAX_32;
    const wideOffset = offset >= MAX_32;
    const wide = [...(wideSize ? [size, size] : []), ...(wideOffset ? [offset] : [])];
    const extraBytes = wide.length === 0 ? 0 : EXTRA_HEADER_BYTES + 8 * wide.length;
    const version = wide.length === 0 ? VERSION : VERSION_ZIP64;
    const header = new Uint8Array(CENTRAL_HEADER_BYTES + name.length + extraBytes);
    const view = new DataView(header.buffer);
    view.setUint32(0, CENTRAL_HEADER, true);
    view.setUint16(4, version, true); // made by
    view.setUint16(6, version, true); // needed
    view.setUint16(8, UTF8_NAME, true);
    view.setUint16(10, STORED, true);
    view.setUint16(12, this.#time, true);
    view.setUint16(14, this.#date, true);
    view.setUint32(16, crc, true);
    view.setUint32(20, wideSize ? MAX_32 : size, true); // compressed
    view.setUint32(24, wideSize ? MAX_32 : size, true); // uncompressed
    view.setUint16(28, name.length, true);
    view.setUint16(30, extraBytes, true);
    view.setUint16(32, 0, true); // comment len
    view.setUint16(34, 0, true); // disk start
    view.setUint16(36, 0, true); // internal attrs
    view.setUint32(38, 0, true); // external attrs
    view.setUint32(42, wideOffset ? MAX_32 : offset, true);
    header.set(name, CENTRAL_HEADER_BYTES);
    if (wide.length > 0) {
      const at = CENTRAL_HEADER_BYTES + name.length;
      view.setUint16(at, ZIP64_EXTRA, true);
      view.setUint16(at + 2, 8 * wide.length, true);
      for (const [index, value] of wide.entries()) setUint64(view, at + 4 + 8 * index, value);
    }
    return header;
  }
}

interface ZipFile {
  readonly name: string;
  readonly crc: number;
  readonly file: Blob;
}

/** Builds a zero-copy Blob archive from pre-checksummed file Blobs. */
export function zipOf(files: readonly ZipFile[], modified: ZipTime): Blob {
  const writer = new ZipWriter(modified);
  const parts: BlobPart[] = [];
  for (const { name, crc, file } of files) parts.push(writer.add(name, crc, file.size), file);
  parts.push(writer.end());
  return new Blob(parts, { type: ZIP_MIME_TYPE });
}
