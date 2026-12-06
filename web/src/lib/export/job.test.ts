import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { MEASURE_RATE } from '../inspect.ts';
import { songTitle } from '../module.ts';
import {
  ARCHIVE_NAME,
  estimatedBytes,
  EXPORT_RATE,
  exportedWords,
  exportFailureWords,
  exportTitle,
  fileName,
  FORMAT_TABLE,
  FORMATS,
  percentWords,
  sizeWords,
  songProgressWords,
  stoppedWords,
  uniquelyNamed,
  type ExportFailure,
  type Format,
} from './job.ts';

const SEED = 0x04e1;
const RUNS = { seed: SEED, numRuns: 2000, includeErrorInReport: true };
const MB = 1024 * 1024;
const KB = 1024;
const UTF8 = new TextEncoder();
const MAX_NAME_CHARACTERS = 120;
const MAX_NAME_BYTES = 255;

// Independent check matching job.ts REFUSED without reusing its regex.
function isRefused(character: string): boolean {
  const code = character.codePointAt(0) ?? 0;
  return '/\\:*?"<>|'.includes(character) || code < 0x20 || (code >= 0x7f && code <= 0x9f);
}

function stemOf(name: string, format: Format): string {
  const { extension } = FORMAT_TABLE[format];
  assert.ok(name.endsWith(extension), `${JSON.stringify(name)} ends with ${extension}`);
  return name.slice(0, -extension.length);
}

test('the table holds one row per format, each with its own name, type and extension, in the dialog\'s order', () => {
  assert.deepEqual(Object.keys(FORMAT_TABLE), [...FORMATS], 'the rows, in the order the dialog offers them');
  assert.equal(new Set(FORMATS).size, FORMATS.length, 'no format twice');
  const types = { wav: 'audio/wav', flac: 'audio/flac', mp3: 'audio/mpeg', ogg: 'audio/ogg' } satisfies Record<Format, string>;
  const extensions = { wav: '.wav', flac: '.flac', mp3: '.mp3', ogg: '.ogg' } satisfies Record<Format, string>;
  for (const format of FORMATS) {
    const row = FORMAT_TABLE[format];
    assert.equal(row.mimeType, types[format], format);
    assert.equal(row.extension, extensions[format], format);
    assert.match(row.name, /^\S.*\S$/, `${format}: a name`);
    assert.match(row.line, /^[A-Z].*\.$/, `${format}: one sentence`);
  }
  assert.equal(new Set(FORMATS.map((format) => FORMAT_TABLE[format].name)).size, FORMATS.length, 'the names differ');
});

test("the dialog's words name one song by its title, or by its file's name while the title is blank, and several by their count (written out by hand)", () => {
  const lead = { title: 'Showcase Lead', file: 'showcase-lead.xm' };
  const wide = { title: '  showcase wide ', file: 'showcase-wide.xm' };
  const untitled = { title: ' ', file: 'showcase-lead.xm' };
  assert.equal(songTitle('  showcase wide ', 'showcase-wide.xm'), 'showcase wide');
  assert.equal(songTitle('   ', 'showcase-wide.xm'), 'showcase-wide.xm');
  assert.equal(songTitle('', ''), '');
  assert.equal(exportTitle([lead]), 'Export ‘Showcase Lead’');
  assert.equal(exportTitle([wide]), 'Export ‘showcase wide’');
  assert.equal(exportTitle([untitled]), 'Export ‘showcase-lead.xm’');
  assert.equal(exportTitle([lead, wide, untitled]), 'Export 3 songs');
  assert.equal(exportTitle([lead, wide]), 'Export 2 songs');
  assert.throws(() => exportTitle([]), /no songs/);
  assert.equal(stoppedWords([lead]), 'Stopped exporting ‘Showcase Lead’.');
  assert.equal(stoppedWords([{ title: '', file: 'x.xm' }]), 'Stopped exporting ‘x.xm’.');
  assert.equal(stoppedWords([lead, wide]), 'Stopped exporting 2 songs.');
  assert.equal(songProgressWords(2, 3, wide), 'Song 2 of 3: showcase wide');
  assert.equal(exportTitle([{ ...lead, subsong: 2 }]), 'Export ‘Showcase Lead (song 3)’');
  assert.equal(exportTitle([{ ...lead, subsong: 0 }]), 'Export ‘Showcase Lead’');
  assert.equal(stoppedWords([{ ...untitled, subsong: 1 }]), 'Stopped exporting ‘showcase-lead.xm (song 2)’.');
  assert.equal(songProgressWords(1, 5, untitled), 'Song 1 of 5: showcase-lead.xm');
  for (const [done, words] of [[0, '0%'], [0.004, '0%'], [0.426, '42%'], [0.999, '99%'], [1, '100%']] as const) assert.equal(percentWords(done), words);
});

test('the note after an export says what it holds, and names what it left out: two by name, more by a count (written out by hand)', () => {
  assert.equal(exportedWords(5, ['x.xm']), 'Exported 4 of 5 songs; ‘x.xm’ could not be read.');
  assert.equal(exportedWords(5, ['x.xm', 'y.xm']), 'Exported 3 of 5 songs; ‘x.xm’ and ‘y.xm’ could not be read.');
  assert.equal(exportedWords(6, ['x.xm', 'y.xm', 'z.xm']), 'Exported 3 of 6 songs; ‘x.xm’ and 2 others could not be read.');
  assert.equal(exportedWords(3, []), 'Exported 3 songs.');
  assert.equal(exportedWords(1, []), 'Exported 1 song.');
});

test('every failure has its sentence, for one song and for several', () => {
  const reasons = Object.values({
    engineUnavailable: { kind: 'engineUnavailable' },
    vorbisUnavailable: { kind: 'vorbisUnavailable' },
    unreadable: { kind: 'unreadable' },
    stopped: { kind: 'stopped' },
  } satisfies {
    readonly [K in ExportFailure['kind']]: Extract<ExportFailure, { readonly kind: K }>;
  });
  for (const reason of reasons) {
    for (const songs of [1, 3]) assert.match(exportFailureWords(reason, songs), /^[A-Z].*\.$/, `${reason.kind}, ${songs}`);
  }
  assert.equal(exportFailureWords({ kind: 'unreadable' }, 1), 'The browser could not read this song’s file.');
  assert.equal(exportFailureWords({ kind: 'unreadable' }, 4), 'The browser could not read any of these songs’ files.');
});

test('an archive is named for the product, and the names in it are unique as unpacking compares them (written out by hand)', () => {
  assert.equal(ARCHIVE_NAME, 'LightTracker export.zip');
  const cases: readonly (readonly [readonly string[], readonly string[]])[] = [
    [['Showcase Lead.wav', 'showcase wide.wav'], ['Showcase Lead.wav', 'showcase wide.wav']],
    [['Showcase Lead.wav', 'Showcase Lead.wav', 'Showcase Lead.wav'], ['Showcase Lead.wav', 'Showcase Lead (2).wav', 'Showcase Lead (3).wav']],
    [['Showcase Lead.wav', 'SHOWCASE LEAD.wav'], ['Showcase Lead.wav', 'SHOWCASE LEAD (2).wav']],
    [['Café.flac', 'Cafe\u0301.flac'], ['Café.flac', 'Café (2).flac']],
    [['straße.wav', 'STRASSE.wav', 'STRAẞE.wav'], ['straße.wav', 'STRASSE (2).wav', 'STRAẞE (3).wav']],
    [['όδος.wav', 'ΌΔΟΣ.wav'], ['όδος.wav', 'ΌΔΟΣ (2).wav']],
    [['song.mp3', 'song (2).mp3', 'song.mp3'], ['song.mp3', 'song (2).mp3', 'song (3).mp3']],
    [['a.wav', 'a.wav', 'a (2).wav'], ['a.wav', 'a (2).wav', 'a (2) (2).wav']],
    [['a.b.ogg', 'a.b.ogg'], ['a.b.ogg', 'a.b (2).ogg']],
    [[], []],
  ];
  for (const [names, expected] of cases) assert.deepEqual(uniquelyNamed(names.map((name) => ({ name }))).map((file) => file.name), expected, JSON.stringify(names));
  const kept = { name: 'a.wav', crc: 1 };
  assert.equal(uniquelyNamed([kept])[0], kept, 'a file whose name is free is the same file');
  assert.deepEqual(uniquelyNamed([kept, { name: 'A.WAV', crc: 2 }]), [kept, { name: 'A (2).WAV', crc: 2 }], 'a renamed file keeps its other fields');
  const longBase = fileName('\u{1F3B5}'.repeat(100), 'x.xm', 'flac');
  const dupes = uniquelyNamed(Array.from({ length: 1500 }, () => ({ name: longBase })));
  assert.equal(new Set(dupes.map((f) => f.name)).size, 1500);
  for (const entry of dupes) assert.ok(UTF8.encode(entry.name).length <= MAX_NAME_BYTES, `${entry.name} exceeds ${MAX_NAME_BYTES} UTF-8 bytes`);
});

test(`an archive's names: one for each, unique ignoring case, each kept unless taken before it, else numbered (seed ${SEED})`, () => {
  const names = fc.array(fc.constantFrom('a.wav', 'A.wav', 'a (2).wav', 'b.wav', 'a', 'a (2)', 'a.flac'), { maxLength: 12 });
  fc.assert(
    fc.property(names, (given) => {
      const unique = uniquelyNamed(given.map((name) => ({ name }))).map((file) => file.name);
      assert.equal(unique.length, given.length, 'one for each');
      const lower = unique.map((name) => name.toLowerCase());
      assert.equal(new Set(lower).size, unique.length, 'unique, ignoring case');
      for (const [index, name] of unique.entries()) {
        const original = given[index] ?? '';
        const taken = lower.slice(0, index).includes(original.toLowerCase());
        if (!taken) assert.equal(name, original, `${original} is kept: no name before it is it`);
        else {
          const dot = original.lastIndexOf('.');
          const [stem, extension] = dot <= 0 ? [original, ''] : [original.slice(0, dot), original.slice(dot)];
          assert.ok(name.startsWith(`${stem} (`) && name.endsWith(`)${extension}`), `${original} -> ${name}`);
          assert.match(name.slice(stem.length + 2, name.length - extension.length - 1), /^[2-9]\d*$|^[1-9]\d+$/, `${original} -> ${name}`);
        }
      }
    }),
    RUNS,
  );
});

test('exports render at the rate the playlist measures at, so a song measured on screen is a whole number of frames', () => {
  assert.equal(EXPORT_RATE, MEASURE_RATE);
});

test(`the WAV estimate is the file's size: 44 header bytes and 4 per frame (seed ${SEED})`, () => {
  fc.assert(
    fc.property(fc.nat({ max: 48000 * 3600 }), (frames) => {
      assert.equal(estimatedBytes('wav', frames / 48000), 44 + 4 * frames);
    }),
    RUNS,
  );
});

test("the MP3 estimate's rate is 320 kbit/s", () => {
  assert.equal(estimatedBytes('mp3', 1000), (1000 * 320_000) / 8);
});

test(`the other estimates: FLAC 55% of WAV, MP3 at 320 kbit/s, Ogg Vorbis at 430 kbit/s (seed ${SEED})`, () => {
  assert.equal(estimatedBytes('ogg', 60), 3_225_000);
  assert.equal(sizeWords(3_225_000), 'about 3.1 MB');
  fc.assert(
    fc.property(fc.nat({ max: 48000 * 3600 }), (frames) => {
      const seconds = frames / 48000;
      const wav = 44 + 4 * frames;
      assert.ok(Math.abs(estimatedBytes('flac', seconds) - 0.55 * wav) <= 0.55 * 44 + 1, `flac at ${frames} frames`);
      assert.ok(Math.abs(estimatedBytes('mp3', seconds) - (seconds * 320_000) / 8) <= 1, `mp3 at ${frames} frames`);
      assert.ok(Math.abs(estimatedBytes('ogg', seconds) - (seconds * 430_000) / 8) <= 1, `ogg at ${frames} frames`);
    }),
    RUNS,
  );
});

test('size words: whole megabytes from 10 MB, tenths from 1 MB, kilobytes below (written out by hand)', () => {
  const cases: readonly (readonly [number, string])[] = [
    [61 * MB, 'about 61 MB'],
    [61.49 * MB, 'about 61 MB'],
    [10 * MB, 'about 10 MB'],
    [9.96 * MB, 'about 10 MB'],
    [9.94 * MB, 'about 9.9 MB'],
    [4.2 * MB, 'about 4.2 MB'],
    [1 * MB, 'about 1.0 MB'],
    [0.96 * MB, 'about 1.0 MB'],
    [0.94 * MB, 'about 963 KB'],
    [820 * KB, 'about 820 KB'],
    [44, 'about 1 KB'],
    [3 * 1024 * MB, 'about 3072 MB'],
  ];
  for (const [bytes, words] of cases) assert.equal(sizeWords(bytes), words, `${bytes} bytes`);
});

test(`size words state the size to within half their last digit (seed ${SEED})`, () => {
  fc.assert(
    fc.property(fc.integer({ min: 512, max: 8 * 1024 * MB }), (bytes) => {
      const words = sizeWords(bytes);
      const match = /^about (\d+)(\.\d)? (MB|KB)$/.exec(words);
      assert.ok(match !== null, words);
      const [, whole = '', tenth = '', unit = ''] = match;
      const value = Number(`${whole}${tenth}`) * (unit === 'MB' ? MB : KB);
      const step = (unit === 'MB' ? MB : KB) * (tenth === '' ? 1 : 0.1);
      assert.ok(Math.abs(value - bytes) <= step / 2 + 1e-6 * bytes, `${bytes} bytes read as ${words}`);
    }),
    RUNS,
  );
});

test('file names: explicit edge cases for titles, forbidden characters, trimming, truncation, and surrogates', () => {
  const cases: readonly (readonly [string, string, Format, string])[] = [
    ['Showcase Lead', 'showcase-lead.xm', 'wav', 'Showcase Lead.wav'],
    ['showcase wide', 'showcase-wide.xm', 'ogg', 'showcase wide.ogg'],
    ['', 'showcase-lead.xm', 'flac', 'showcase-lead.flac'],
    ['   ', 'a.b.xm', 'mp3', 'a.b.mp3'],
    ['', 'no extension', 'wav', 'no extension.wav'],
    ['AC/DC: Live?', 'x.xm', 'wav', 'AC-DC- Live-.wav'],
    ['back\\slash*star"quote<less>more|bar', 'x.xm', 'wav', 'back-slash-star-quote-less-more-bar.wav'],
    ['tab\there\nnewline\u007fdel\u0085next', 'x.xm', 'flac', 'tab-here-newline-del-next.flac'],
    ['"*<>|', 'x.xm', 'wav', '-----.wav'],
    ['  padded  ', 'x.xm', 'ogg', 'padded.ogg'],
    ['', '.xm', 'wav', 'song.wav'],
    ['', '', 'mp3', 'song.mp3'],
    [' ', '   .xm', 'flac', 'song.flac'],
    ['x'.repeat(200), 'x.xm', 'wav', `${'x'.repeat(120)}.wav`],
    [`${'a'.repeat(119)} b`, 'x.xm', 'wav', `${'a'.repeat(119)}.wav`],
    // 4-byte emoji: 255 - 5 (.flac max ext) = 250 -> floor(250/4) = 62.
    ['\u{1F3B5}'.repeat(130), 'x.xm', 'ogg', `${'\u{1F3B5}'.repeat(62)}.ogg`],
    ['Cafe\u0301', 'x.xm', 'wav', 'Café.wav'],
    ['trailing...', 'x.xm', 'wav', 'trailing.wav'],
    ['...', 'x.xm', 'wav', 'song.wav'],
    ['CON', 'x.xm', 'wav', '_CON.wav'],
    ['nul.extra', 'x.xm', 'flac', '_nul.extra.flac'],
    ['COM1', 'x.xm', 'mp3', '_COM1.mp3'],
    ['LPT\u00b9', 'x.xm', 'ogg', '_LPT\u00b9.ogg'],
    ['lone \ud800 surrogate', 'x.xm', 'wav', 'lone � surrogate.wav'],
  ];
  for (const [title, file, format, expected] of cases) assert.equal(fileName(title, file, format), expected, JSON.stringify([title, file]));
});

test('a later song\'s file name says which song of its file it is, the name cut to keep room for it (written out by hand)', () => {
  assert.equal(fileName('Three songs', 'x.s3m', 'wav', 1), 'Three songs (song 2).wav');
  assert.equal(fileName('', 'tunes.s3m', 'flac', 2), 'tunes (song 3).flac');
  assert.equal(fileName('Three songs', 'x.s3m', 'ogg', 0), 'Three songs.ogg', 'the first song: no suffix');
  assert.equal(fileName('', '', 'mp3', 1), 'song (song 2).mp3');
  const long = fileName('x'.repeat(200), 'x.xm', 'wav', 9);
  assert.equal(long, `${'x'.repeat(MAX_NAME_CHARACTERS - ' (song 10)'.length)} (song 10).wav`);
});

const text = fc.oneof(
  fc.string({ unit: 'binary', maxLength: 160 }),
  fc.string({ unit: fc.constantFrom('a', 'Z', '0', ' ', '.', '/', ':', '*', '?', '"', '<', '>', '|', '\\', '\t', '\u0000', '\u0085', ' ', 'é', '\u{1F3B5}'), maxLength: 200 }),
);
const formats = fc.constantFrom(...FORMATS);

test(`file names: never empty, at most ${MAX_NAME_CHARACTERS} characters and ${MAX_NAME_BYTES} UTF-8 bytes, nothing refused, NFC, trimmed, well formed (seed ${SEED})`, () => {
  fc.assert(
    fc.property(text, text, formats, (title, file, format) => {
      const full = fileName(title, file, format);
      const stem = stemOf(full, format);
      assert.ok(stem.length > 0, 'not empty');
      assert.ok(UTF8.encode(full).length <= MAX_NAME_BYTES, `${UTF8.encode(full).length} UTF-8 bytes`);
      const characters = Array.from(stem);
      assert.ok(characters.length <= MAX_NAME_CHARACTERS, `${characters.length} characters`);
      assert.ok(!characters.some(isRefused), `${JSON.stringify(stem)} holds no refused character`);
      assert.equal(stem, stem.trim(), 'trimmed');
      assert.ok(!stem.endsWith('.'), `${JSON.stringify(stem)} has no trailing dot`);
      assert.equal(full, full.normalize('NFC'), 'NFC normalized');
      assert.ok(stem.isWellFormed(), 'no lone surrogate');
    }),
    RUNS,
  );
});

test(`file names: a name made once is made again from itself; the format changes only the extension (seed ${SEED})`, () => {
  fc.assert(
    fc.property(text, text, text, formats, formats, (title, file, otherFile, format, other) => {
      const stem = stemOf(fileName(title, file, format), format);
      assert.equal(fileName(stem, otherFile, format), `${stem}${FORMAT_TABLE[format].extension}`, 'idempotent');
      assert.equal(stemOf(fileName(title, file, other), other), stem, 'the same stem in every format');
    }),
    RUNS,
  );
});

const clean = fc
  .string({ unit: fc.constantFrom('a', 'Z', '0', ' ', '.', '-', '_', 'é', '\u{1F3B5}'), minLength: 1, maxLength: MAX_NAME_CHARACTERS })
  .filter((name) => {
    const trimmed = name.trim();
    return trimmed !== '' && !trimmed.endsWith('.') && UTF8.encode(trimmed).length <= 250;
  });

test(`file names: a title is kept as it is, trimmed; a blank title gives the file's name without its extension (seed ${SEED})`, () => {
  fc.assert(
    fc.property(clean, text, formats, (title, file, format) => {
      assert.equal(fileName(title, file, format), `${title.trim()}${FORMAT_TABLE[format].extension}`);
    }),
    RUNS,
  );
  fc.assert(
    fc.property(fc.constantFrom('', ' ', '\t  '), clean, fc.constantFrom('.xm', '.XM', '.mod', ''), formats, (blank, base, extension, format) => {
      const file = `${base}${extension}`;
      const expected = extension === '' && base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
      const stem = expected.trim().replace(/[. ]+$/g, '').trimEnd();
      assert.equal(fileName(blank, file, format), `${stem === '' ? 'song' : stem}${FORMAT_TABLE[format].extension}`, JSON.stringify(file));
    }),
    RUNS,
  );
});
