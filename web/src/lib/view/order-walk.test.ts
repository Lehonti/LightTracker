import assert from 'node:assert/strict';
import { test } from 'node:test';
import { specialFixtureBytes } from '../../../../test/support/corpus.ts';
import { getShippedHost } from '../../../../test/support/wasm-host.ts';
import { CELL_BYTES, CELL_FIELD, patternAt, rowsOf, type Module } from '../module.ts';
import { firstSong, offsetRow, seekRow, type RowCursor, type SongSpan } from './timeline.ts';

const EFFECT_JUMP = 11;
const EFFECT_PATTERN_BREAK = 13;
const EFFECT_EXTENDED = 14;
const EFFECT_EXTENDED_ST3 = 48;
const EFFECT_JUMP_AT_PATTERN_END = 56;
const EXTENDED_LOOP = 6;
const ST3_EXTENDED_LOOP = 0xb;

const MAGIC = [0x4c, 0x54, 0x4f, 0x57, 0x01] as const;

interface RowStep {
  readonly order: number;
  readonly row: number;
}

interface OutsideRun {
  readonly at: RowStep;
  readonly ended: boolean;
  readonly rows: readonly RowStep[];
}

interface MainCase {
  readonly leading: boolean;
  readonly bytes: Uint8Array;
  readonly openedOk: boolean;
  readonly loopRows: readonly RowStep[];
  readonly passEnded: boolean;
  readonly passRows: readonly RowStep[];
  readonly outside: OutsideRun | undefined;
}

interface LaterSubsong {
  readonly passRows: readonly RowStep[];
  readonly loopRows: readonly RowStep[];
}

interface LaterCase {
  readonly bytes: Uint8Array;
  readonly openedOk: boolean;
  readonly songCount: number;
  readonly subsongs: readonly LaterSubsong[];
}

interface EdgeCase {
  readonly bytes: Uint8Array;
  readonly passRows: readonly RowStep[];
}

interface OrderWalkCases {
  readonly main: readonly MainCase[];
  readonly later: readonly LaterCase[];
  readonly edges: readonly EdgeCase[];
}

function readOrderWalkCases(): OrderWalkCases {
  const raw = specialFixtureBytes('order-walk-cases.bin');
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  let offset = 0;

  const readU8 = (): number => {
    assert.ok(offset + 1 <= raw.byteLength, 'unexpected EOF reading u8');
    const value = view.getUint8(offset);
    offset += 1;
    return value;
  };
  const readU16 = (): number => {
    assert.ok(offset + 2 <= raw.byteLength, 'unexpected EOF reading u16');
    const value = view.getUint16(offset, true);
    offset += 2;
    return value;
  };
  const readU32 = (): number => {
    assert.ok(offset + 4 <= raw.byteLength, 'unexpected EOF reading u32');
    const value = view.getUint32(offset, true);
    offset += 4;
    return value;
  };
  const readBytes = (): Uint8Array => {
    const length = readU32();
    assert.ok(offset + length <= raw.byteLength, 'unexpected EOF reading bytes');
    const slice = raw.subarray(offset, offset + length);
    offset += length;
    return slice;
  };
  const readRowSteps = (): readonly RowStep[] => {
    const count = readU32();
    const steps: RowStep[] = [];
    for (let i = 0; i < count; i++) {
      steps.push({ order: readU16(), row: readU16() });
    }
    return steps;
  };

  for (const byte of MAGIC) {
    assert.equal(readU8(), byte, 'order-walk-cases.bin magic mismatch');
  }

  const mainCount = readU32();
  const main: MainCase[] = [];
  for (let i = 0; i < mainCount; i++) {
    const leading = readU8() !== 0;
    const bytes = readBytes();
    const openedOk = readU8() !== 0;
    if (!openedOk) {
      main.push({ leading, bytes, openedOk: false, loopRows: [], passEnded: false, passRows: [], outside: undefined });
      continue;
    }
    const loopRows = readRowSteps();
    const passEnded = readU8() !== 0;
    const passRows = readRowSteps();
    const hasOutside = readU8() !== 0;
    let outside: OutsideRun | undefined;
    if (hasOutside) {
      const at: RowStep = { order: readU16(), row: readU16() };
      const ended = readU8() !== 0;
      const rows = readRowSteps();
      outside = { at, ended, rows };
    }
    main.push({ leading, bytes, openedOk: true, loopRows, passEnded, passRows, outside });
  }

  const laterCount = readU32();
  const later: LaterCase[] = [];
  for (let i = 0; i < laterCount; i++) {
    const bytes = readBytes();
    const openedOk = readU8() !== 0;
    if (!openedOk) {
      later.push({ bytes, openedOk: false, songCount: 0, subsongs: [] });
      continue;
    }
    const songCount = readU16();
    const subsongs: LaterSubsong[] = [];
    for (let subsong = 0; subsong < songCount; subsong++) {
      const passRows = readRowSteps();
      const loopRows = readRowSteps();
      subsongs.push({ passRows, loopRows });
    }
    later.push({ bytes, openedOk: true, songCount, subsongs });
  }

  const edgeCount = readU32();
  const edges: EdgeCase[] = [];
  for (let i = 0; i < edgeCount; i++) {
    const bytes = readBytes();
    const passRows = readRowSteps();
    edges.push({ bytes, passRows });
  }

  assert.equal(offset, raw.byteLength, 'order-walk-cases.bin has unread trailing bytes');
  return { main, later, edges };
}

const CASES = readOrderWalkCases();
const HOST = getShippedHost();

function movesPlay(effect: number, parameter: number): boolean {
  return (
    effect === EFFECT_JUMP ||
    effect === EFFECT_JUMP_AT_PATTERN_END ||
    effect === EFFECT_PATTERN_BREAK ||
    (effect === EFFECT_EXTENDED && parameter >> 4 === EXTENDED_LOOP) ||
    (effect === EFFECT_EXTENDED_ST3 && parameter >> 4 === ST3_EXTENDED_LOOP)
  );
}

// Excludes rows with jump/break/loop commands (seekRow doesn't follow them), plus the last row of patterns with ST2 Bxx (acts at pattern end).
function jumpsAt(module: Module, order: number, row: number): boolean {
  const pattern = module.patterns[patternAt(module, order) ?? -1];
  if (pattern === undefined) return false;
  const cellAt = (at: number): [number, number] => [pattern.cells[at * CELL_BYTES + CELL_FIELD.effect] ?? 0, pattern.cells[at * CELL_BYTES + CELL_FIELD.parameter] ?? 0];
  for (let channel = 0; channel < module.channels; channel++) {
    if (movesPlay(...cellAt(row * module.channels + channel))) return true;
  }
  if (row !== pattern.rows - 1) return false;
  for (let at = 0; at < pattern.rows * module.channels; at++) if (cellAt(at)[0] === EFFECT_JUMP_AT_PATTERN_END) return true;
  return false;
}

function walked(module: Module, from: RowStep, loops: boolean, song: SongSpan = firstSong(module)): RowStep | undefined {
  const cursor: RowCursor = { order: 0, row: 0, pattern: 0, rows: 0 };
  return seekRow(module, from.order, from.row, 1, loops, cursor, song) ? { order: cursor.order, row: cursor.row } : undefined;
}

test(`the views' walk lands where the engine plays at every row from which no command moves play, in 'loop' mode, in a pass until the pass first leaves the list, and in a run a seek began outside the song's pass, which ends where it leaves the list`, () => {
  const seen = { endInside: 0, leadingEnd: 0, unwritten: 0, goesOnAfterLeaving: 0, seekOutsideThePass: 0, screamTracker2: 0, refused: 0, songs: 0 };
  for (const entry of CASES.main) {
    const read = HOST.openSong(entry.bytes);
    assert.equal(read.ok, entry.openedOk, 'shipped host agrees on open/refuse');
    if (!read.ok) {
      seen.refused++;
      continue;
    }
    let module: Module;
    try {
      module = read.value.facts().module;
    } finally {
      read.value.free();
    }
    seen.songs++;
    if (module.format === 'stm') seen.screamTracker2++;
    if (module.sequenceEnds.length > 0) seen.endInside++;
    if (entry.leading) seen.leadingEnd++;
    if (module.orders.some((pattern) => pattern >= module.patterns.length)) seen.unwritten++;
    const looped = entry.loopRows;
    for (let at = 0; at + 1 < looped.length; at++) {
      const from = looped[at];
      if (from === undefined || jumpsAt(module, from.order, from.row)) continue;
      assert.deepStrictEqual(walked(module, from, true), looped[at + 1], `'loop' after ${JSON.stringify(from)}`);
    }
    assert.equal(entry.passEnded, true, 'the pass ends');
    const passRows = entry.passRows;
    for (let at = 0; at + 1 < passRows.length; at++) {
      const from = passRows[at];
      if (from === undefined || jumpsAt(module, from.order, from.row)) continue;
      const next = walked(module, from, false);
      if (next === undefined) {
        if (at + 2 < passRows.length) seen.goesOnAfterLeaving++;
        break;
      }
      assert.deepStrictEqual(next, passRows[at + 1], `'pass' after ${JSON.stringify(from)}`);
    }
    const own = new Set(passRows.map(({ order, row }) => `${order}:${row}`));
    const outside = module.orders.flatMap((_, order) => Array.from({ length: rowsOf(module, order) }, (_, row) => ({ order, row }))).find(({ order, row }) => !own.has(`${order}:${row}`));
    assert.deepStrictEqual(entry.outside?.at, outside, 'first row outside the pass matches');
    if (entry.outside === undefined) continue;
    seen.seekOutsideThePass++;
    assert.equal(entry.outside.ended, true, 'the run ends');
    const runRows = entry.outside.rows;
    for (let at = 0; at + 1 < runRows.length; at++) {
      const from = runRows[at];
      if (from === undefined || jumpsAt(module, from.order, from.row)) continue;
      assert.deepStrictEqual(walked(module, from, false), runRows[at + 1], `run from ${JSON.stringify(entry.outside.at)}, after ${JSON.stringify(from)}`);
    }
  }
  console.log(`generated: ${JSON.stringify(seen)}`);
  for (const kind of ['endInside', 'leadingEnd', 'unwritten', 'goesOnAfterLeaving', 'seekOutsideThePass', 'screamTracker2'] as const) assert.ok(seen[kind] > 10, `only ${seen[kind]} songs: ${kind}`);
});

test(`a later song's walk, from its first order and looping back to it, lands where the engine plays that song`, () => {
  // Subsongs restart at their first order if they hit a row owned by an earlier song (unknown to seekRow).
  const seen = { songs: 0, laterSongs: 0, stepsChecked: 0, wraps: 0, extraOrders: 0, intoEarlierSong: 0 };
  const key = ({ order, row }: RowStep): string => `${order}:${row}`;
  for (const entry of CASES.later) {
    const read = HOST.openSong(entry.bytes);
    assert.equal(read.ok, entry.openedOk, 'shipped host agrees on open/refuse');
    if (!read.ok) continue;
    let module: Module;
    let songs: number;
    try {
      module = read.value.facts().module;
      songs = read.value.songCount();
    } finally {
      read.value.free();
    }
    assert.equal(songs, entry.songCount, 'shipped host agrees on song count');
    seen.songs++;
    if (module.extraOrders !== undefined) seen.extraOrders++;
    const earlier = new Set<string>();
    for (let song = 1; song < songs; song++) {
      seen.laterSongs++;
      const prev = entry.subsongs[song - 1];
      const current = entry.subsongs[song];
      assert.ok(prev !== undefined && current !== undefined, `missing subsong ${song}`);
      for (const row of prev.passRows) earlier.add(key(row));
      const looped = current.loopRows;
      const start = looped[0];
      assert.ok(start !== undefined && start.row === 0, `song ${song} starts on a row 0`);
      const span: SongSpan = { first: start.order, restart: start.order };
      assert.equal(offsetRow(module, start.order, 0, -1, true, span), undefined, `song ${song}: nothing before its first row`);
      for (let at = 0; at + 1 < looped.length; at++) {
        const from = looped[at];
        if (from === undefined || jumpsAt(module, from.order, from.row)) continue;
        const next = looped[at + 1];
        const walk = walked(module, from, true, span);
        if (walk !== undefined && earlier.has(key(walk))) {
          assert.deepStrictEqual(next, { order: start.order, row: 0 }, `song ${song} starts over where it meets ${JSON.stringify(walk)}`);
          seen.intoEarlierSong++;
          continue;
        }
        assert.deepStrictEqual(walk, next, `song ${song}, 'loop' after ${JSON.stringify(from)}`);
        seen.stepsChecked++;
        if (next !== undefined && next.order === start.order && next.row === 0 && from.order !== start.order) seen.wraps++;
      }
    }
  }
  console.log(`later songs: ${JSON.stringify(seen)}`);
  for (const kind of ['laterSongs', 'wraps', 'extraOrders', 'intoEarlierSong'] as const) assert.ok(seen[kind] > 10, `only ${seen[kind]}: ${kind}`);
});

test(`where play leaves the list and goes on at a restart order not yet played, the walk without looping stops`, () => {
  const firstEdge = CASES.edges[0];
  const secondEdge = CASES.edges[1];
  assert.ok(firstEdge !== undefined && secondEdge !== undefined, 'premise: first two edge cases present');
  const read = HOST.openSong(firstEdge.bytes);
  if (!read.ok) return assert.fail('refused');
  let module: Module;
  try {
    module = read.value.facts().module;
  } finally {
    read.value.free();
  }
  const pass = firstEdge.passRows;
  const leaving = pass.findIndex(({ order, row }) => order === 2 && row === 63);
  assert.deepStrictEqual(pass[leaving + 1], { order: 1, row: 0 }, 'play goes on at the restart order');
  assert.equal(offsetRow(module, 2, 63, 1, false), undefined, 'the walk stops');
  assert.deepStrictEqual({ ...offsetRow(module, 2, 63, 1, true) }, { order: 1, row: 0, pattern: 1, rows: 64 }, 'looping, it lands there');
  const past = HOST.openSong(secondEdge.bytes);
  if (!past.ok) return assert.fail('refused');
  past.value.free();
  assert.deepStrictEqual(secondEdge.passRows[64], { order: 1, row: 0 });
});

test(`the walk leaves the list after an order an end code follows, though orders follow it`, () => {
  const thirdEdge = CASES.edges[2];
  assert.ok(thirdEdge !== undefined, 'premise: third edge case present');
  const read = HOST.openSong(thirdEdge.bytes);
  if (!read.ok) return assert.fail('refused');
  let module: Module;
  try {
    module = read.value.facts().module;
  } finally {
    read.value.free();
  }
  assert.equal(offsetRow(module, 0, 63, 1, false), undefined);
  assert.deepStrictEqual({ ...offsetRow(module, 0, 63, 1, true) }, { order: 0, row: 0, pattern: 0, rows: 64 });
  assert.deepStrictEqual({ ...offsetRow(module, 1, 63, 1, false) }, { order: 2, row: 0, pattern: 2, rows: 64 });
});
