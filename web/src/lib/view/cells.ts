import { CELL_BYTES, CELL_FIELD, type CellWords, type Module } from '../module.ts';
import { unreachable } from '../result.ts';

export const DETAILS_RICHEST_FIRST = ['full', 'noteInstrument', 'note'] as const;

export type Detail = (typeof DETAILS_RICHEST_FIRST)[number];

type CellField = 'note' | 'instrument' | 'volume' | 'effect';

interface ColumnGroup {
  readonly field: CellField;
  readonly start: number;
  readonly width: number;
}

export interface CellColumns {
  readonly groups: Readonly<Record<Detail, readonly ColumnGroup[]>>;
  readonly chars: Readonly<Record<Detail, number>>;
}

function charsOf(groups: readonly ColumnGroup[]): number {
  const last = groups.at(-1);
  return last === undefined ? 0 : last.start + last.width;
}

function columnsFor(volume: number): CellColumns {
  const groups: Record<Detail, readonly ColumnGroup[]> = {
    full: [
      { field: 'note', start: 0, width: 3 },
      { field: 'instrument', start: 4, width: 2 },
      { field: 'volume', start: 7, width: volume },
      { field: 'effect', start: 8 + volume, width: 3 },
    ],
    noteInstrument: [
      { field: 'note', start: 0, width: 3 },
      { field: 'instrument', start: 4, width: 2 },
    ],
    note: [{ field: 'note', start: 0, width: 3 }],
  };
  return { groups, chars: { full: charsOf(groups.full), noteInstrument: charsOf(groups.noteInstrument), note: charsOf(groups.note) } };
}

/** Default 2-char volume column layout (non-IT formats). */
export const COLUMNS: CellColumns = columnsFor(2);

const columnsOfWidth = new Map<number, CellColumns>([[2, COLUMNS]]);
const columnsOfWords = new WeakMap<CellWords, CellColumns>();

/** Cached column layout sized to the song's widest volume word. */
export function columnsOf(words: CellWords): CellColumns {
  const known = columnsOfWords.get(words);
  if (known !== undefined) return known;
  const volume = words.volumes.reduce((widest, word) => Math.max(widest, word.length), 0);
  let columns = columnsOfWidth.get(volume);
  if (columns === undefined) {
    columns = columnsFor(volume);
    columnsOfWidth.set(volume, columns);
  }
  columnsOfWords.set(words, columns);
  return columns;
}

/** Mark bit for a non-empty note; bits 0..3 mark empty groups by index. */
export const HAS_NOTE = 1 << 4;

export interface CellTexts {
  readonly detail: Detail;
  readonly channels: number;
  /** Interned distinct cell strings; index 0 is always '' (all groups empty). */
  readonly texts: readonly string[];
  /** Index into `texts` per cell, flattened in Pattern.cells order. */
  readonly textOf: Uint32Array;
  /** Per-cell bitmask: bit g for empty group g, HAS_NOTE for a non-empty note. */
  readonly marks: Uint8Array;
  /** Start cell index per pattern, with total cell count at index `patterns.length`. */
  readonly firstCell: Uint32Array;
}

function isEmptyField(field: CellField, cells: Uint8Array, at: number): boolean {
  switch (field) {
    case 'note':
      return (cells[at + CELL_FIELD.note] ?? 0) === 0;
    case 'instrument':
      return (cells[at + CELL_FIELD.instrument] ?? 0) === 0;
    case 'volume':
      return (cells[at + CELL_FIELD.volume] ?? 0) === 0;
    case 'effect':
      return (cells[at + CELL_FIELD.effect] ?? 0) === 0 && (cells[at + CELL_FIELD.parameter] ?? 0) === 0;
    default:
      return unreachable(field);
  }
}

// Binary search over strictly ascending `(effect << 8) | parameter` keys.
function effectWordOf(words: CellWords, effect: number, parameter: number): string {
  if (effect === 0 && parameter === 0) return '...';
  const target = ((effect & 0xff) << 8) | (parameter & 0xff);
  const keys = words.effectKeys;
  let low = 0;
  let high = keys.length - 1;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    const candidate = keys[mid] ?? -1;
    if (candidate === target) return words.effectWords[mid] ?? '...';
    if (candidate < target) low = mid + 1;
    else high = mid - 1;
  }
  return '...';
}

function fieldText(words: CellWords, field: CellField, cells: Uint8Array, at: number): string {
  switch (field) {
    case 'note':
      return words.notes[cells[at + CELL_FIELD.note] ?? 0] ?? '???';
    case 'instrument':
      return words.instruments[cells[at + CELL_FIELD.instrument] ?? 0] ?? '??';
    case 'volume':
      return words.volumes[cells[at + CELL_FIELD.volume] ?? 0] ?? '..';
    case 'effect':
      return effectWordOf(words, cells[at + CELL_FIELD.effect] ?? 0, cells[at + CELL_FIELD.parameter] ?? 0);
    default:
      return unreachable(field);
  }
}

function textOfCell(words: CellWords, groups: readonly ColumnGroup[], cells: Uint8Array, at: number): string {
  let line = '';
  for (const { field, start } of groups) if (!isEmptyField(field, cells, at)) line = line.padEnd(start) + fieldText(words, field, cells, at);
  return line;
}

// Pack up to 5 cell bytes into one exact JS integer (< 2 ** 40).
function keyOf(detail: Detail, cells: Uint8Array, at: number): number {
  const note = cells[at + CELL_FIELD.note] ?? 0;
  if (detail === 'note') return note;
  const instrument = (cells[at + CELL_FIELD.instrument] ?? 0) * 0x100;
  if (detail === 'noteInstrument') return note + instrument;
  return (
    note +
    instrument +
    (cells[at + CELL_FIELD.volume] ?? 0) * 0x1_0000 +
    (cells[at + CELL_FIELD.effect] ?? 0) * 0x100_0000 +
    (cells[at + CELL_FIELD.parameter] ?? 0) * 0x1_0000_0000
  );
}

export function cellTexts(module: Module, words: CellWords, detail: Detail): CellTexts {
  const groups = columnsOf(words).groups[detail];
  const firstCell = new Uint32Array(module.patterns.length + 1);
  for (const [index, pattern] of module.patterns.entries()) {
    firstCell[index + 1] = (firstCell[index] ?? 0) + pattern.rows * module.channels;
  }
  const count = firstCell[module.patterns.length] ?? 0;
  const textOf = new Uint32Array(count);
  const marks = new Uint8Array(count);
  const texts = [''];
  const indexOfText = new Map<string, number>([['', 0]]);
  const indexOfKey = new Map<number, number>();
  for (const [index, pattern] of module.patterns.entries()) {
    const first = firstCell[index] ?? 0;
    const cells = pattern.rows * module.channels;
    for (let cell = 0; cell < cells; cell++) {
      const at = cell * CELL_BYTES;
      let mark = (pattern.cells[at + CELL_FIELD.note] ?? 0) === 0 ? 0 : HAS_NOTE;
      for (let group = 0; group < groups.length; group++) {
        const field = groups[group]?.field;
        if (field !== undefined && isEmptyField(field, pattern.cells, at)) mark |= 1 << group;
      }
      marks[first + cell] = mark;
      const key = keyOf(detail, pattern.cells, at);
      let text = indexOfKey.get(key);
      if (text === undefined) {
        const line = textOfCell(words, groups, pattern.cells, at);
        text = indexOfText.get(line);
        if (text === undefined) {
          text = texts.length;
          texts.push(line);
          indexOfText.set(line, text);
        }
        indexOfKey.set(key, text);
      }
      textOf[first + cell] = text;
    }
  }
  return { detail, channels: module.channels, texts, textOf, marks, firstCell };
}

/** Index in `textOf`/`marks` for (pattern, row, channel), or undefined if out of range. Zero-allocation. */
export function cellAt(cells: CellTexts, pattern: number, row: number, channel: number): number | undefined {
  const first = cells.firstCell[pattern];
  const end = cells.firstCell[pattern + 1];
  if (first === undefined || end === undefined || row < 0 || channel < 0 || channel >= cells.channels) return undefined;
  const index = first + row * cells.channels + channel;
  return index < end ? index : undefined;
}
