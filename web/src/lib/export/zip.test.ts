import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { crc32 as zlibCrc32 } from 'node:zlib';
import fc from 'fast-check';
import { specialFixtureBytes } from '../../../../test/support/corpus.ts';
import { DEFAULT_LISTENING, encoderOf } from '../../../../test/support/export.ts';
import { infoZipTest, pythonEntries } from '../../../../test/support/unzip.ts';
import { getShippedHost } from '../../../../test/support/wasm-host.ts';
import { FORMATS } from './job.ts';
import { EXPORT_BLOCK_FRAMES, renderSong } from './render.ts';
import { checksummed, crc32, crc32Combine, zipOf, ZipWriter, zipTimeOf } from './zip.ts';

const SEED = 0x219;
const RUNS = { seed: SEED, numRuns: 300, includeErrorInReport: true };
const RATE = 48000;
const ASCII = new TextEncoder();
// Odd second tests MS-DOS 2-second truncation (43 -> 42).
const TIME: ReturnType<typeof zipTimeOf> = { year: 2026, month: 11, day: 14, hours: 9, minutes: 30, seconds: 43 };
const TIME_READ = [2026, 11, 14, 9, 30, 42];
const MAX_32 = 0xffffffff;
const FIVE_GB = 5_000_000_000;

function concat(first: Uint8Array, second: Uint8Array): Uint8Array {
  const joined = new Uint8Array(first.length + second.length);
  joined.set(first);
  joined.set(second, first.length);
  return joined;
}

const sha256 = (bytes: Uint8Array): string => createHash('sha256').update(bytes).digest('hex');
const bytesOf = async (blob: Blob): Promise<Uint8Array> => new Uint8Array(await blob.arrayBuffer());

const SHORT_49 = specialFixtureBytes('zip-short-49.xm');
const SHORT_52 = specialFixtureBytes('zip-short-52.xm');
const SHORT_44 = specialFixtureBytes('zip-short-44.xm');

function rendered(bytes: Uint8Array, format: (typeof FORMATS)[number]): { readonly file: Blob; readonly crc: number; readonly hasHead: boolean } {
  const encoder = encoderOf(format, RATE);
  const opened = getShippedHost().openSong(bytes);
  if (!opened.ok) {
    encoder.free();
    return assert.fail(`zip fixture refused: ${JSON.stringify(opened.error)}`);
  }
  const session = opened.value;
  let hasHead = false;
  try {
    const checked = checksummed({
      write: (left, right) => encoder.write(left, right),
      finish: () => {
        const finished = encoder.finish();
        hasHead = finished.head.byteLength > 0;
        return finished;
      },
      free: () => { encoder.free(); },
    });
    const { file } = renderSong(session, RATE, EXPORT_BLOCK_FRAMES, checked.encoder, () => {}, DEFAULT_LISTENING);
    return { file, crc: checked.crc(), hasHead };
  } finally {
    session.free();
    encoder.free();
  }
}

function fields(bytes: Uint8Array, at: number, widths: readonly (2 | 4 | 8)[]): readonly number[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const values: number[] = [];
  let offset = at;
  for (const width of widths) {
    values.push(width === 2 ? view.getUint16(offset, true) : width === 4 ? view.getUint32(offset, true) : Number(view.getBigUint64(offset, true)));
    offset += width;
  }
  return values;
}

// APPNOTE 6.3.10 field widths (4.3.7, 4.3.12, 4.3.14-16).
const LOCAL = [4, 2, 2, 2, 2, 2, 4, 4, 4, 2, 2] as const;
const CENTRAL = [4, 2, 2, 2, 2, 2, 2, 4, 4, 4, 2, 2, 2, 2, 2, 4, 4] as const;
const ZIP64_END = [4, 8, 2, 2, 4, 4, 8, 8, 8, 8] as const;
const ZIP64_LOCATOR = [4, 4, 8, 4] as const;
const END = [4, 2, 2, 2, 2, 4, 4, 2] as const;
const DOS_TIME = (9 << 11) | (30 << 5) | 21;
const DOS_DATE = (46 << 9) | (11 << 5) | 14;

test('crc32 gives the check values, continues across parts, and matches zlib on any bytes; crc32Combine joins two CRCs', () => {
  assert.equal(crc32(ASCII.encode('123456789'), 0), 0xcbf43926, 'the CRC-32 check value');
  assert.equal(crc32(ASCII.encode('The quick brown fox jumps over the lazy dog'), 0), 0x414fa339);
  assert.equal(crc32(new Uint8Array(0), 0), 0);
  fc.assert(
    fc.property(fc.uint8Array({ maxLength: 3000 }), fc.uint8Array({ maxLength: 3000 }), (first, second) => {
      const whole = concat(first, second);
      assert.equal(crc32(whole, 0), zlibCrc32(whole), 'zlib');
      assert.equal(crc32(second, crc32(first, 0)), crc32(whole, 0), 'continued');
      assert.equal(crc32Combine(crc32(first, 0), crc32(second, 0), second.length), crc32(whole, 0), 'combined');
    }),
    RUNS,
  );
  for (const zeros of [1, 7, 8, 1000, 1 << 20]) {
    const before = ASCII.encode('head');
    const run = new Uint8Array(zeros);
    assert.equal(crc32Combine(crc32(before, 0), crc32(run, 0), zeros), zlibCrc32(concat(before, run)), `${zeros} zero bytes`);
  }
});

test(`crc32Combine is associative over lengths past 2^32, which no buffer here can hold (seed ${SEED})`, () => {
  const crcs = fc.integer({ min: 0, max: MAX_32 });
  // Length >= 1: empty buffer has only CRC 0.
  const lengths = fc.oneof(fc.integer({ min: 1, max: 100 }), fc.integer({ min: 2 ** 31, max: 2 ** 40 }), fc.constant(2 ** 32));
  fc.assert(
    fc.property(crcs, crcs, crcs, lengths, lengths, (a, b, c, lengthB, lengthC) => {
      const left = crc32Combine(crc32Combine(a, b, lengthB), c, lengthC);
      const right = crc32Combine(a, crc32Combine(b, c, lengthC), lengthB + lengthC);
      assert.equal(left, right);
    }),
    RUNS,
  );
  assert.throws(() => crc32Combine(1, 2, -1), RangeError);
  assert.throws(() => crc32Combine(1, 2, 0.5), RangeError);
});

test("checksummed: every format's file has the CRC-32 of its bytes, its head (made last) first and its tail last", async () => {
  const heads = new Set<boolean>();
  for (const format of FORMATS) {
    const { file, crc, hasHead } = rendered(SHORT_49, format);
    const bytes = await bytesOf(file);
    assert.equal(crc, zlibCrc32(bytes), format);
    heads.add(hasHead);
  }
  assert.deepEqual([...heads].toSorted(), [false, true], 'formats with and without a head');
  const unfinished = checksummed(encoderOf('wav', RATE));
  assert.throws(() => unfinished.crc(), /once its encoder has finished/);
  unfinished.encoder.free();
});

test('rendered songs zipped read back in Python and unzip -t: every name (UTF-8), size, CRC, byte and the time', async (t) => {
  const songs = [
    { name: 'Showcase Lead.wav', ...rendered(SHORT_49, 'wav') },
    { name: 'Ünïcödé — 歌 ‘x’ (2).flac', ...rendered(SHORT_52, 'flac') },
    { name: 'showcase wide.mp3', ...rendered(SHORT_44, 'mp3') },
  ];
  const archive = zipOf(songs, TIME);
  assert.equal(archive.type, 'application/zip');
  const bytes = await bytesOf(archive);
  const entries = pythonEntries(bytes, 'read');
  assert.deepEqual(entries.map((entry) => entry.name), songs.map((song) => song.name), 'the names, in order');
  for (const [index, song] of songs.entries()) {
    const entry = entries[index];
    assert.ok(entry !== undefined, song.name);
    const file = await bytesOf(song.file);
    assert.deepEqual(
      { size: entry.size, compressedSize: entry.compressedSize, crc: entry.crc, sha256: entry.sha256, method: entry.method, utf8: (entry.flags & 0x800) !== 0, time: entry.time },
      { size: file.length, compressedSize: file.length, crc: zlibCrc32(file), sha256: sha256(file), method: 0, utf8: true, time: TIME_READ },
      song.name,
    );
  }
  const tested = await infoZipTest(bytes);
  if (tested === undefined) {
    t.diagnostic('unzip is not installed: Info-ZIP did not read the archive');
    return;
  }
  assert.equal(tested.status, 0, tested.output);
  assert.match(tested.output, /No errors detected in compressed data/);
  for (const song of songs) assert.ok(tested.output.includes(song.name), `unzip lists ${song.name}: ${tested.output}`);
});

test('an archive of no files is its end record alone, which Python reads as empty', async () => {
  const bytes = await bytesOf(zipOf([], TIME));
  assert.deepEqual(fields(bytes, 0, END), [0x06054b50, 0, 0, 0, 0, 0, 0, 0]);
  assert.equal(bytes.length, 22);
  assert.deepEqual(pythonEntries(bytes, 'list'), []);
});

test('ZIP64, field by field: a file of 5 GB, given by its size alone, the file after it past 4 GiB, then one that is both', () => {
  const writer = new ZipWriter(TIME);
  const big = writer.add('big.wav', 0x12345678, FIVE_GB);
  assert.deepEqual(fields(big, 0, LOCAL), [0x04034b50, 45, 0x0800, 0, DOS_TIME, DOS_DATE, 0x12345678, MAX_32, MAX_32, 7, 20]);
  assert.equal(new TextDecoder().decode(big.subarray(30, 37)), 'big.wav');
  assert.deepEqual(fields(big, 37, [2, 2, 8, 8]), [0x0001, 16, FIVE_GB, FIVE_GB]);
  assert.equal(big.length, 30 + 7 + 20);

  const after = writer.add('after.wav', 0x9abcdef0, 10);
  assert.deepEqual(fields(after, 0, LOCAL), [0x04034b50, 20, 0x0800, 0, DOS_TIME, DOS_DATE, 0x9abcdef0, 10, 10, 9, 0], 'a small file stays classic');
  const afterOffset = big.length + FIVE_GB;

  const both = writer.add('both.flac', 0x0badf00d, FIVE_GB + 1);
  assert.deepEqual(fields(both, 0, LOCAL), [0x04034b50, 45, 0x0800, 0, DOS_TIME, DOS_DATE, 0x0badf00d, MAX_32, MAX_32, 9, 20]);
  assert.deepEqual(fields(both, 39, [2, 2, 8, 8]), [0x0001, 16, FIVE_GB + 1, FIVE_GB + 1]);
  const bothOffset = afterOffset + after.length + 10;
  const directoryStart = bothOffset + both.length + FIVE_GB + 1;

  const end = writer.end();
  assert.deepEqual(fields(end, 0, CENTRAL), [0x02014b50, 45, 45, 0x0800, 0, DOS_TIME, DOS_DATE, 0x12345678, MAX_32, MAX_32, 7, 20, 0, 0, 0, 0, 0]);
  assert.deepEqual(fields(end, 46 + 7, [2, 2, 8, 8]), [0x0001, 16, FIVE_GB, FIVE_GB]);
  const second = 46 + 7 + 20;
  assert.deepEqual(fields(end, second, CENTRAL), [0x02014b50, 45, 45, 0x0800, 0, DOS_TIME, DOS_DATE, 0x9abcdef0, 10, 10, 9, 12, 0, 0, 0, 0, MAX_32]);
  assert.deepEqual(fields(end, second + 46 + 9, [2, 2, 8]), [0x0001, 8, afterOffset]);
  const third = second + 46 + 9 + 12;
  assert.deepEqual(fields(end, third, CENTRAL), [0x02014b50, 45, 45, 0x0800, 0, DOS_TIME, DOS_DATE, 0x0badf00d, MAX_32, MAX_32, 9, 28, 0, 0, 0, 0, MAX_32]);
  assert.deepEqual(fields(end, third + 46 + 9, [2, 2, 8, 8, 8]), [0x0001, 24, FIVE_GB + 1, FIVE_GB + 1, bothOffset]);
  const directoryBytes = third + 46 + 9 + 28;
  assert.deepEqual(fields(end, directoryBytes, ZIP64_END), [0x06064b50, 44, 45, 45, 0, 0, 3, 3, directoryBytes, directoryStart]);
  assert.deepEqual(fields(end, directoryBytes + 56, ZIP64_LOCATOR), [0x07064b50, 0, directoryStart + directoryBytes, 1]);
  assert.deepEqual(fields(end, directoryBytes + 76, END), [0x06054b50, 0, 0, 3, 3, directoryBytes, MAX_32, 0]);
  assert.equal(end.length, directoryBytes + 76 + 22);

  const archive = concat(concat(concat(concat(big, after), new Uint8Array(10)), both), end);
  const holes = [{ at: big.length, bytes: FIVE_GB }, { at: bothOffset + both.length, bytes: FIVE_GB + 1 }];
  const listed = pythonEntries(archive, holes);
  assert.deepEqual(
    listed.map(({ name, size, compressedSize, crc, extractVersion, offset }) => ({ name, size, compressedSize, crc, extractVersion, offset })),
    [
      { name: 'big.wav', size: FIVE_GB, compressedSize: FIVE_GB, crc: 0x12345678, extractVersion: 45, offset: 0 },
      { name: 'after.wav', size: 10, compressedSize: 10, crc: 0x9abcdef0, extractVersion: 45, offset: afterOffset },
      { name: 'both.flac', size: FIVE_GB + 1, compressedSize: FIVE_GB + 1, crc: 0x0badf00d, extractVersion: 45, offset: bothOffset },
    ],
  );
});

function endSignatures(end: Uint8Array, directoryBytes: number): readonly number[] {
  const tail = end.length - directoryBytes;
  if (tail === 22) return fields(end, directoryBytes, [4]);
  assert.equal(tail, 56 + 20 + 22, `end records of ${tail} bytes`);
  return [...fields(end, directoryBytes, [4]), ...fields(end, directoryBytes + 56, [4]), ...fields(end, directoryBytes + 76, [4])];
}
const CLASSIC_END = [0x06054b50];
const ZIP64_ENDS = [0x06064b50, 0x07064b50, 0x06054b50];

test('ZIP64 begins where a classic field would hold its own marker: at 0xFFFFFFFF for a size or an offset', () => {
  for (const [size, version, stated, extra] of [[MAX_32 - 1, 20, MAX_32 - 1, 0], [MAX_32, 45, MAX_32, 20]] as const) {
    const header = new ZipWriter(TIME).add('a', 0, size);
    assert.deepEqual(fields(header, 0, LOCAL).filter((_, index) => [1, 7, 8, 10].includes(index)), [version, stated, stated, extra], `a size of ${size}`);
  }
  for (const [start, stated, extra] of [[MAX_32 - 1, MAX_32 - 1, 0], [MAX_32, MAX_32, 12]] as const) {
    const writer = new ZipWriter(TIME);
    writer.add('a', 0, start - 31);
    writer.add('b', 0, 0);
    const end = writer.end();
    const second = 46 + 1;
    const [offsetField, extraLength] = [fields(end, second, CENTRAL)[16], fields(end, second, CENTRAL)[11]];
    assert.deepEqual([offsetField, extraLength], [stated, extra], `a header at ${start}`);
  }
  for (const [start, signatures] of [[MAX_32 - 1, CLASSIC_END], [MAX_32, ZIP64_ENDS]] as const) {
    const writer = new ZipWriter(TIME);
    writer.add('a', 0, start - 31);
    assert.deepEqual(endSignatures(writer.end(), 46 + 1), signatures, `a directory at ${start}`);
  }
});

test('ZIP64 begins at 65535 files, the classic count fields\' marker: 65534 stay classic; Python lists all 65536', () => {
  for (const [count, signatures] of [[65534, CLASSIC_END], [65535, ZIP64_ENDS], [65536, ZIP64_ENDS]] as const) {
    const writer = new ZipWriter(TIME);
    const headers: Uint8Array[] = [];
    for (let file = 0; file < count; file += 1) headers.push(writer.add(`${file}.wav`, 0, 0));
    const end = writer.end();
    const names = headers.reduce((sum, header) => sum + header.length - 30, 0);
    const directoryBytes = 46 * count + names;
    assert.deepEqual(endSignatures(end, directoryBytes), signatures, `${count} files`);
    const classicEnd = fields(end, end.length - 22, END);
    const stated = count >= 0xffff ? 0xffff : count;
    assert.deepEqual([classicEnd[3], classicEnd[4]], [stated, stated], `${count} files: the end record's counts`);
    if (count >= 65535) assert.deepEqual(fields(end, directoryBytes, ZIP64_END).slice(6, 8), [count, count], "the ZIP64 record's counts");
    if (count === 65536) {
      const archive = new Uint8Array(headers.reduce((sum, header) => sum + header.length, 0) + end.length);
      let at = 0;
      for (const part of [...headers, end]) {
        archive.set(part, at);
        at += part.length;
      }
      assert.equal(pythonEntries(archive, 'list').length, count);
    }
  }
});

test('a ZIP time is packed as MS-DOS packs it; a date the format cannot hold becomes its nearest; a wrong field is refused', () => {
  const header = new ZipWriter(TIME).add('a', 0, 0);
  assert.deepEqual(fields(header, 10, [2, 2]), [DOS_TIME, DOS_DATE]);
  assert.deepEqual(zipTimeOf(new Date(2026, 10, 14, 9, 30, 43)), TIME, 'local time, month from 1');
  assert.deepEqual(zipTimeOf(new Date(1979, 11, 31, 23, 59, 59)), { year: 1980, month: 1, day: 1, hours: 0, minutes: 0, seconds: 0 });
  assert.deepEqual(zipTimeOf(new Date(2108, 0, 1)), { year: 2107, month: 12, day: 31, hours: 23, minutes: 59, seconds: 58 });
  for (const wrong of [{ year: 1979 }, { year: 2108 }, { month: 0 }, { month: 13 }, { day: 0 }, { day: 32 }, { hours: 24 }, { minutes: 60 }, { seconds: 60 }, { seconds: 1.5 }]) {
    assert.throws(() => new ZipWriter({ ...TIME, ...wrong }), RangeError, JSON.stringify(wrong));
  }
});

test('the writer refuses what no archive holds: an empty or overlong name, a wrong size or CRC, a file after the end', () => {
  const writer = new ZipWriter(TIME);
  assert.throws(() => writer.add('', 0, 0), RangeError, 'an empty name');
  assert.throws(() => writer.add('x'.repeat(65536), 0, 0), RangeError, 'a name over 65535 bytes');
  assert.equal(writer.add('é'.repeat(32767), 0, 0).length, 30 + 65534, 'a name of 65534 bytes, two to a character');
  for (const size of [-1, 0.5, 2 ** 53]) assert.throws(() => writer.add('a', 0, size), RangeError, `a size of ${size}`);
  for (const crc of [-1, 2 ** 32, 1.5]) assert.throws(() => writer.add('a', crc, 0), RangeError, `a CRC of ${crc}`);
  writer.end();
  assert.throws(() => writer.add('a', 0, 0), /after its end/);
  assert.throws(() => writer.end(), /ended twice/);
});
