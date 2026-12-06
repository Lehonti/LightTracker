import assert from 'node:assert/strict';
import { test } from 'node:test';
import { multiSongS3m } from '../../../test/support/multi-song.ts';
import { getShippedHost } from '../../../test/support/wasm-host.ts';
import type { Instrument } from './module.ts';
import {
  CELL_BYTES,
  CELL_FIELD,
  firstOrderOf,
  KEY_OFF_NOTE,
  LAST_NOTE,
  orderIndex,
  orderStep,
  rowsOf,
  songOrders,
  TICK_SECONDS_AT_ONE_BPM,
} from './module.ts';

test('each song of a file lists the orders it plays: the first its whole list, a later one those its pass reaches', () => {
  const read = getShippedHost().openSong(multiSongS3m());
  if (!read.ok) return assert.fail('refused');
  const song = read.value;
  try {
    const { module } = song.facts();
    const timelines = [0, 1, 2].map((index) => song.measureSong(index, 48_000));
    assert.deepEqual(timelines.map((timeline, index) => songOrders(module, timeline, index)), [[0, 1], [2], [3, 4, 5]]);
    assert.deepEqual(timelines.map(firstOrderOf), [0, 2, 3], 'each pass starts at its first order');
  } finally {
    song.free();
  }
  assert.equal(firstOrderOf({ seconds: 1, orderStarts: [] }), 0, 'a timeline naming no start: order 0');
});

test('a choice of an order lands on the last listed at or before it, or the first', () => {
  const orders = [3, 4, 7];
  assert.deepEqual([-1, 0, 3, 4, 5, 6, 7, 9, Number.NaN].map((order) => orderIndex(orders, order)), [0, 0, 0, 1, 1, 1, 2, 2, 0]);
  assert.equal(orderIndex([], 2), 0);
});

test('← and → step to the listed order before or after the playing one and rest at either end, as the desktop does', () => {
  // Mirrors crates/lighttracker-app/tests/state_machine.rs.
  const orders = [2, 3, 5, 9];
  const steps = [2, 5, 7, 9, 0].map((playing) => [orderStep(orders, playing, -1), orderStep(orders, playing, 1)]);
  assert.deepEqual(steps, [[undefined, 3], [3, 9], [3, 9], [5, undefined], [undefined, 3]]);
  assert.deepEqual([orderStep([0, 1], 1, 1), orderStep([0, 1], 0, -1), orderStep([], 0, 1)], [undefined, undefined, undefined]);
});

test('a tick lasts 2.5 s over the tempo: 20 ms at FT2\'s default 125 BPM, its 50 Hz', () => {
  assert.equal((TICK_SECONDS_AT_ONE_BPM / 125) * 1000, 20);
});

test('note bytes 1..96 play eight octaves, and 97 releases the key', () => {
  assert.equal(LAST_NOTE, 8 * 12);
  assert.equal(KEY_OFF_NOTE, LAST_NOTE + 1);
});

test('an order whose pattern is missing plays FT2\'s empty pattern of 64 rows', () => {
  const read = getShippedHost().openSong(multiSongS3m());
  if (!read.ok) return assert.fail('refused');
  const song = read.value;
  try {
    const { module } = song.facts();
    assert.equal(rowsOf({ ...module, orders: [module.patterns.length] }, 0), 64);
  } finally {
    song.free();
  }
});

test('a cell holds its five fields in the XM\'s order: note, instrument, volume column, effect, parameter', () => {
  assert.deepEqual(Object.entries(CELL_FIELD), [['note', 0], ['instrument', 1], ['volume', 2], ['effect', 3], ['parameter', 4]]);
  assert.equal(Object.keys(CELL_FIELD).length, CELL_BYTES);
});

test('an instrument\'s auto-vibrato is one of the five closed waveforms, never an arbitrary type byte', () => {
  const waveforms = [0, 1, 2, 3, 4] satisfies readonly Instrument['vibratoType'][];
  assert.deepEqual(waveforms, [0, 1, 2, 3, 4]);
  const byte = {
    name: '',
    samples: [],
    keymap: new Uint8Array(96),
    volumeEnvelope: undefined,
    panningEnvelope: undefined,
    vibratoType: 5,
    vibratoSweep: 0,
    vibratoDepth: 0,
    vibratoRate: 0,
    fadeout: 0,
  };
  // @ts-expect-error BECAUSE: type byte 5 is outside VibratoType (the parser reads out-of-range bytes as sine with a warning)
  const instrument: Instrument = byte;
  assert.equal(instrument.vibratoType, 5);
});
