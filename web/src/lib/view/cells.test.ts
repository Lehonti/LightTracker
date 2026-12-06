import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { specialFixtureBytes } from '../../../../test/support/corpus.ts';
import { SHOWCASE_XM, showcaseModule, type ShowcaseXmName } from '../../../../test/support/showcase-modules.ts';
import { getShippedHost } from '../../../../test/support/wasm-host.ts';
import { CELL_BYTES, type CellWords, type Module, type Pattern } from '../module.ts';
import { cellAt, cellTexts, columnsOf, COLUMNS, DETAILS_RICHEST_FIRST, HAS_NOTE, type CellTexts, type Detail } from './cells.ts';
import { hex2 } from './text.ts';

const SEED = 20261114;
const QUIET = /^\.+$/;

const SEMITONES = ['C-', 'C#', 'D-', 'D#', 'E-', 'F-', 'F#', 'G-', 'G#', 'A-', 'A#', 'B-'] as const;
const VOLUME_PREFIX: Readonly<Record<number, string>> = {
  0x60: '-',
  0x70: '+',
  0x80: 'd',
  0x90: 'u',
  0xa0: 's',
  0xb0: 'v',
  0xc0: 'p',
  0xd0: 'l',
  0xe0: 'r',
  0xf0: 'm',
};

const XM_NOTES: readonly string[] = Array.from({ length: 256 }, (_, byte) => {
  if (byte === 0) return '...';
  if (byte === 97) return '==.';
  const zero = byte - 1;
  return `${SEMITONES[zero % 12] ?? '??'}${Math.floor(zero / 12)}`;
});
const XM_INSTRUMENTS: readonly string[] = Array.from({ length: 256 }, (_, byte) => (byte === 0 ? '..' : hex2(byte)));
const XM_VOLUMES: readonly string[] = Array.from({ length: 256 }, (_, byte) => {
  if (byte === 0) return '..';
  if (byte < 0x60) return hex2(byte);
  const prefix = VOLUME_PREFIX[byte & 0xf0];
  return prefix === undefined ? '..' : `${prefix}${(byte & 0x0f).toString(16).toUpperCase()}`;
});

function xmCellWordsFor(patterns: readonly Pattern[]): CellWords {
  const keys = new Set<number>([0]);
  for (const { cells } of patterns) {
    for (let at = 0; at + CELL_BYTES <= cells.length; at += CELL_BYTES) {
      const eff = cells[at + 3] ?? 0;
      const param = cells[at + 4] ?? 0;
      keys.add((eff << 8) | param);
    }
  }
  const sorted = [...keys].sort((a, b) => a - b);
  const effectKeys = Uint16Array.from(sorted);
  const effectWords = sorted.map((key) => {
    if (key === 0) return '...';
    const eff = key >> 8;
    const param = key & 0xff;
    return eff < 16 ? `${eff.toString(16).toUpperCase()}${hex2(param)}` : `${String.fromCharCode(55 + eff)}${hex2(param)}`;
  });
  return { notes: XM_NOTES, instruments: XM_INSTRUMENTS, volumes: XM_VOLUMES, effectKeys, effectWords };
}

interface OpenedShowcase {
  readonly label: ShowcaseXmName;
  readonly module: Module;
  readonly words: CellWords;
}

function openShowcase(name: ShowcaseXmName): OpenedShowcase {
  const opened = getShippedHost().openSong(showcaseModule(name));
  if (!opened.ok) throw new Error(`${name} refused: ${JSON.stringify(opened.error)}`);
  try {
    return { label: name, module: opened.value.facts().module, words: opened.value.words() };
  } finally {
    opened.value.free();
  }
}

const SHOWCASES: readonly OpenedShowcase[] = SHOWCASE_XM.map(openShowcase);

test('the groups sit one space apart: 13, 6 and 3 characters (derived by hand)', () => {
  assert.deepStrictEqual(COLUMNS.chars, { full: 13, noteInstrument: 6, note: 3 });
  for (const detail of DETAILS_RICHEST_FIRST) {
    const groups = COLUMNS.groups[detail];
    for (let index = 1; index < groups.length; index++) {
      const [before, after] = [groups[index - 1], groups[index]];
      assert.ok(before !== undefined && after !== undefined);
      assert.equal(after.start, before.start + before.width + 1, `${detail}: group ${index}`);
    }
    assert.equal(groups[0]?.start, 0, detail);
  }
});

function effectMapOf(words: CellWords): ReadonlyMap<number, string> {
  const map = new Map<number, string>();
  for (let i = 0; i < words.effectKeys.length; i++) {
    const key = words.effectKeys[i];
    const word = words.effectWords[i];
    if (key !== undefined && word !== undefined) map.set(key, word);
  }
  return map;
}

function expected(
  words: CellWords,
  effects: ReadonlyMap<number, string>,
  module: Module,
  pattern: number,
  row: number,
  channel: number,
  detail: Detail,
): { line: string; quiet: number; hasNote: boolean } {
  const pat = module.patterns[pattern];
  const off = (row * module.channels + channel) * CELL_BYTES;
  const note = pat?.cells[off] ?? 0;
  const inst = pat?.cells[off + 1] ?? 0;
  const vol = pat?.cells[off + 2] ?? 0;
  const eff = pat?.cells[off + 3] ?? 0;
  const param = pat?.cells[off + 4] ?? 0;
  const noteWord = words.notes[note] ?? '...';
  const instWord = inst === 0 ? '..' : (words.instruments[inst] ?? '..');
  const volWord = words.volumes[vol] ?? '..';
  const effWord = eff === 0 && param === 0 ? '...' : (effects.get((eff << 8) | param) ?? '...');
  const columns = columnsOf(words);
  const line = `${noteWord} ${instWord} ${volWord} ${effWord}`.slice(0, columns.chars[detail]);
  let shown = line;
  let quiet = 0;
  for (const [group, { start, width }] of columns.groups[detail].entries()) {
    if (!QUIET.test(line.slice(start, start + width))) continue;
    quiet |= 1 << group;
    shown = shown.slice(0, start) + ' '.repeat(width) + shown.slice(start + width);
  }
  return { line: shown.trimEnd(), quiet, hasNote: note !== 0 };
}

function checkEveryCell(
  module: Module,
  words: CellWords,
  detail: Detail,
  label: string,
): { readonly texts: CellTexts; readonly cells: number; readonly blank: number; readonly partly: number; readonly notes: number; readonly full: number } {
  const texts = cellTexts(module, words, detail);
  const effects = effectMapOf(words);
  const columns = columnsOf(words);
  const seen = { cells: 0, blank: 0, partly: 0, notes: 0, full: 0 };
  const all = (1 << columns.groups[detail].length) - 1;
  for (const [pattern, { rows }] of module.patterns.entries()) {
    for (let row = 0; row < rows; row++) {
      for (let channel = 0; channel < module.channels; channel++) {
        const index = cellAt(texts, pattern, row, channel);
        assert.ok(index !== undefined, `${label}: no index for ${pattern}/${row}/${channel}`);
        const want = expected(words, effects, module, pattern, row, channel, detail);
        const where = `${label} ${detail}: pattern ${pattern}, row ${row}, channel ${channel}`;
        assert.equal(texts.texts[texts.textOf[index] ?? -1], want.line, where);
        assert.equal((texts.marks[index] ?? -1) & ~HAS_NOTE, want.quiet, `${where}: quiet groups`);
        assert.equal(((texts.marks[index] ?? 0) & HAS_NOTE) !== 0, want.hasNote, `${where}: note`);
        seen.cells++;
        if (want.quiet === all) seen.blank++;
        else if (want.quiet === 0) seen.full++;
        else seen.partly++;
        if (want.hasNote) seen.notes++;
      }
    }
  }
  return { texts, ...seen };
}

function assertInterned(texts: CellTexts, label: string): void {
  assert.equal(texts.texts[0], '', `${label}: the first text is the blank one`);
  assert.equal(new Set(texts.texts).size, texts.texts.length, `${label}: a text is held twice`);
  assert.ok(texts.textOf.every((index) => index < texts.texts.length), `${label}: an index past the texts`);
}

test(`an Impulse Tracker song's volume words take three characters, and its effect a space after them (written out by hand)`, () => {
  const opened = getShippedHost().openSong(specialFixtureBytes('cells-impulse.it'));
  if (!opened.ok) return assert.fail(`refused: ${JSON.stringify(opened.error)}`);
  try {
    const { module } = opened.value.facts();
    const words = opened.value.words();
    const columns = columnsOf(words);
    assert.deepStrictEqual(columns.chars, { full: 14, noteInstrument: 6, note: 3 });
    assert.deepStrictEqual(columns.groups.full.map(({ start, width }) => [start, width]), [[0, 3], [4, 2], [7, 3], [11, 3]]);
    assert.equal(columnsOf(words), columns, 'one layout for the song');
    const full = cellTexts(module, words, 'full');
    const shown = (row: number): string | undefined => full.texts[full.textOf[cellAt(full, 0, row, 0) ?? -1] ?? -1];
    assert.equal(shown(0), 'C-5 01 v64 A06');
    assert.equal(shown(1), 'C-5');
    assert.equal((full.marks[cellAt(full, 0, 1, 0) ?? -1] ?? 0) & ~HAS_NOTE, 0b1110);
    const lead = SHOWCASES[0] ?? assert.fail('no showcase module');
    const xm = cellTexts(lead.module, lead.words, 'full');
    assert.ok(xm.texts.every((text) => text.length <= COLUMNS.chars.full), 'an XM cell fits 13 characters');
  } finally {
    opened.value.free();
  }
});

test(`every cell of both showcase modules, at every detail, shows its formatted fields with quiet groups blank`, () => {
  for (const { label, module, words } of SHOWCASES) {
    for (const detail of DETAILS_RICHEST_FIRST) {
      const seen = checkEveryCell(module, words, detail, label);
      assertInterned(seen.texts, `${label} ${detail}`);
      assert.ok(seen.blank > 0 && seen.full > 0 && seen.notes > 0, `${label} ${detail}: ${JSON.stringify({ cells: seen.cells, blank: seen.blank, partly: seen.partly, notes: seen.notes, full: seen.full })}`);
      if (detail !== 'note') assert.ok(seen.partly > 0, `${label} ${detail}: no cell partly written`);
    }
  }
});

test(`random patterns of every byte a tracker writes match at every detail (seed ${SEED})`, () => {
  // Cap note bytes at 120: 121+ format octave 10 in 4 chars (XM notes are 1..97).
  const cell = fc.tuple(
    fc.oneof(fc.constant(0), fc.integer({ min: 1, max: 97 }), fc.integer({ min: 98, max: 120 })),
    fc.oneof(fc.constant(0), fc.integer({ min: 1, max: 255 })),
    fc.oneof(fc.constant(0), fc.integer({ min: 1, max: 255 })),
    fc.oneof(fc.constant(0), fc.integer({ min: 1, max: 35 })),
    fc.oneof(fc.constant(0), fc.integer({ min: 1, max: 255 })),
  );
  const modules = fc.integer({ min: 1, max: 6 }).chain((channels) =>
    fc.array(fc.integer({ min: 1, max: 12 }).chain((rows) => fc.array(cell, { minLength: rows * channels, maxLength: rows * channels }).map((cells) => ({ rows, cells }))), { minLength: 1, maxLength: 4 })
      .map((patterns) => ({ channels, patterns })),
  );
  const seen = { cells: 0, blank: 0, partly: 0, notes: 0, full: 0 };
  fc.assert(
    fc.property(modules, ({ channels, patterns }) => {
      const base = SHOWCASES[0];
      if (base === undefined) throw new Error('no showcase module');
      const builtPatterns: readonly Pattern[] = patterns.map(({ rows, cells }) => ({ rows, cells: Uint8Array.from(cells.flat()) }));
      const module: Module = {
        ...base.module,
        channels,
        patterns: builtPatterns,
      };
      const words = xmCellWordsFor(builtPatterns);
      for (const detail of DETAILS_RICHEST_FIRST) {
        const counts = checkEveryCell(module, words, detail, 'random');
        assertInterned(counts.texts, `random ${detail}`);
        if (detail !== 'full') continue;
        seen.cells += counts.cells;
        seen.blank += counts.blank;
        seen.partly += counts.partly;
        seen.notes += counts.notes;
        seen.full += counts.full;
      }
    }),
    { seed: SEED, numRuns: 300 },
  );
  for (const [kind, total] of Object.entries(seen)) assert.ok(total > 100, `only ${total} cells: ${kind}`);
});

test(`cellAt numbers every cell once and refuses a pattern, row or channel the module lacks`, () => {
  const showcase = SHOWCASES[0];
  if (showcase === undefined) throw new Error('no showcase module');
  const { module, words } = showcase;
  const texts = cellTexts(module, words, 'note');
  const indices = new Set<number>();
  for (const [pattern, { rows }] of module.patterns.entries()) {
    for (let row = 0; row < rows; row++) {
      for (let channel = 0; channel < module.channels; channel++) {
        const index = cellAt(texts, pattern, row, channel);
        assert.ok(index !== undefined);
        indices.add(index);
      }
    }
  }
  assert.equal(indices.size, texts.textOf.length, 'every index is met exactly once');
  assert.equal(texts.textOf.length, module.patterns.reduce((sum, { rows }) => sum + rows * module.channels, 0));
  const lastRows = module.patterns.at(-1)?.rows ?? 0;
  for (const [pattern, row, channel] of [
    [-1, 0, 0],
    [module.patterns.length, 0, 0],
    [0, -1, 0],
    [0, module.patterns[0]?.rows ?? 0, 0],
    [module.patterns.length - 1, lastRows, 0],
    [0, 0, -1],
    [0, 0, module.channels],
  ] as const) {
    assert.equal(cellAt(texts, pattern, row, channel), undefined, JSON.stringify({ pattern, row, channel }));
  }
});
