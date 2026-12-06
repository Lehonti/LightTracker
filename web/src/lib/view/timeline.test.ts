import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { evenly, labeled, showcaseModuleOf, showcaseModules, type Labeled } from '../../../../test/support/fixtures.ts';
import { multiSongReorderedS3m, multiSongS3m } from '../../../../test/support/multi-song.ts';
import { getShippedHost } from '../../../../test/support/wasm-host.ts';
import type { EngineView } from '../engine/protocol.ts';
import { rowsOf, type Module } from '../module.ts';
import { firstSong, offsetRow, seekRow, smoothRow, songSpanOf, type RowCursor, type SongSpan } from './timeline.ts';

const SEED = 20261113;
const SHOWCASES = showcaseModules();
const MOST_PATTERNS = Math.max(...SHOWCASES.map(({ value }) => value.patterns.length));
const MOST_ORDERS = Math.max(...SHOWCASES.map(({ value }) => value.orders.length));

// Vary pattern lengths: showcase modules only use 64-row patterns.
const songs: fc.Arbitrary<Labeled<Module>> = fc.oneof(
  fc.constantFrom(...SHOWCASES),
  fc
    .record({
      showcase: fc.constantFrom(...SHOWCASES),
      rows: fc.array(fc.integer({ min: 1, max: 256 }), { minLength: MOST_PATTERNS, maxLength: MOST_PATTERNS }),
      restartOrder: fc.integer({ min: 0, max: MOST_ORDERS + 1 }),
      missingPattern: fc.boolean(),
    })
    .map(({ showcase, rows, restartOrder, missingPattern }) => {
      const module = showcase.value;
      const varied: Module = {
        ...module,
        patterns: module.patterns.map((pattern, index) => ({ ...pattern, rows: rows[index] ?? 64 })),
        restartOrder,
        orders: missingPattern ? [...module.orders, module.patterns.length] : module.orders,
      };
      return labeled(`${showcase.label}, rows ${rows.join(' ')}, restart ${restartOrder}, missing pattern ${missingPattern}`, varied);
    }),
);

test(`offsetRow keeps row bounds, wraps only when looping, and agrees with stepping by 1 (seed ${SEED})`, () => {
  const seen = { varied: 0, sameOrder: 0, otherOrder: 0, wrapped: 0, leftTheSong: 0 };
  const walks = fc.record({
    order: fc.integer({ min: -2, max: MOST_ORDERS + 2 }),
    row: fc.integer({ min: -70, max: 300 }),
    offset: fc.integer({ min: -300, max: 300 }),
    loops: fc.boolean(),
  });
  fc.assert(
    fc.property(songs, walks, (song, { order, row, offset, loops }) => {
      const module = song.value;
      const at = offsetRow(module, order, row, offset, loops);
      if (at !== undefined) {
        assert.ok(at.row >= 0 && at.row < at.rows, `row ${at.row} of ${at.rows}`);
        assert.equal(at.rows, rowsOf(module, at.order));
        assert.equal(at.pattern, module.orders[at.order] ?? 0);
      } else {
        assert.equal(loops, false, 'a looping walk over non-empty patterns always lands');
      }
      if (!SHOWCASES.includes(song)) seen.varied++;
      if (at === undefined) seen.leftTheSong++;
      else if (loops && offsetRow(module, order, row, offset, false) === undefined) seen.wrapped++;
      else if (at.order === order) seen.sameOrder++;
      else seen.otherOrder++;
    }),
    { seed: SEED, numRuns: 4000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 200, `only ${count} walks: ${kind}`);
});

test('offsetRow handles an empty order list and a restart order past the end without throwing', () => {
  for (const { value } of SHOWCASES) {
    for (const module of [{ ...value, orders: [] }, { ...value, restartOrder: value.orders.length + 3 }]) {
      for (const [order, row, offset] of [[0, 0, 0], [0, 10, 200], [0, 10, -200], [-1, 70, 0], [module.orders.length - 1, 63, 130]] as const) {
        for (const loops of [true, false]) {
          const at = offsetRow(module, order, row, offset, loops);
          if (at !== undefined) {
            assert.ok(at.row >= 0 && at.row < at.rows);
          } else {
            assert.equal(loops, false);
          }
        }
      }
    }
  }
});

test(`offsetRow walks back to where it started whenever it stays inside the song (seed ${SEED})`, () => {
  let inside = 0;
  let outside = 0;
  const starts = fc.record({ orderSeed: fc.nat(), rowSeed: fc.nat(), offset: fc.integer({ min: -300, max: 300 }), loops: fc.boolean() });
  fc.assert(
    fc.property(songs, starts, ({ value: module }, { orderSeed, rowSeed, offset, loops }) => {
      const order = orderSeed % module.orders.length;
      const row = rowSeed % rowsOf(module, order);
      const there = offsetRow(module, order, row, offset, loops);
      if (offsetRow(module, order, row, offset, false) === undefined) {
        outside++;
        return;
      }
      inside++;
      assert.ok(there !== undefined, 'a walk that stays inside the song lands, looping or not');
      assert.ok(there.row >= 0 && there.row < there.rows, `row ${there.row} of ${there.rows}`);
      const back = offsetRow(module, there.order, there.row, -offset, loops);
      assert.deepStrictEqual({ order: back?.order, row: back?.row }, { order, row });
    }),
    { seed: SEED, numRuns: 3000 },
  );
  assert.ok(inside > 1000 && outside > 100, `${inside} walks inside the song, ${outside} out of it`);
});

const views: fc.Arbitrary<EngineView> = fc.record({
  order: fc.integer({ min: 0, max: 60 }),
  pattern: fc.integer({ min: 0, max: 60 }),
  row: fc.integer({ min: 0, max: 255 }),
  rows: fc.integer({ min: 1, max: 256 }),
  tick: fc.integer({ min: 0, max: 31 }),
  speed: fc.integer({ min: 0, max: 31 }),
  tempo: fc.integer({ min: 0, max: 255 }),
  globalVolume: fc.integer({ min: 0, max: 64 }),
  frames: fc.nat(),
  seconds: fc.double({ min: 0, max: 3600, noNaN: true }),
  ended: fc.boolean(),
  loopCount: fc.nat(),
  channels: fc.constant([]),
});

test(`smoothRow stays within its row and advances by at most one tick, over seeded random views (seed ${SEED})`, () => {
  const seen = { paused: 0, playing: 0, beforeTheReport: 0, overATick: 0, lastTick: 0, noSpeed: 0, noTempo: 0, delayedPause: 0 };
  const elapsed = fc.oneof(evenly(-50, 60), fc.double({ min: -50, max: 60, noNaN: true }), fc.integer({ min: 0, max: 100_000 }));
  fc.assert(
    fc.property(views, elapsed, fc.boolean(), (view, elapsedMs, playing) => {
      const row = smoothRow(view, elapsedMs, playing);
      assert.ok(row >= view.row && row < view.row + 1, `smoothRow ${row} outside row ${view.row}`);
      const speed = Math.max(view.speed, 1);
      const pausedRow = smoothRow(view, 0, false);
      assert.ok(row >= pausedRow, 'playing never moves backward behind the reported tick');
      if (!playing) assert.equal(row, view.row + Math.min(view.tick / speed, 0.999));
      else {
        const tickMs = 2500 / Math.max(view.tempo, 1);
        const want = view.row + Math.min((view.tick + Math.min(Math.max(elapsedMs, 0) / tickMs, 1)) / speed, 0.999);
        assert.equal(row, want);
      }
      if (!playing) seen.paused++;
      else seen.playing++;
      if (elapsedMs < 0) seen.beforeTheReport++;
      if (elapsedMs > 2500 / Math.max(view.tempo, 1)) seen.overATick++;
      if (view.tick + 1 >= view.speed) seen.lastTick++;
      if (view.speed === 0) seen.noSpeed++;
      if (view.tempo === 0) seen.noTempo++;
      if (!playing && view.tick >= Math.max(view.speed, 1)) seen.delayedPause++;
    }),
    { seed: SEED, numRuns: 4000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 5, `only ${count} views: ${kind}`);
});

test('smoothRow moves a row on by ticks, a tick lasting 2500 / tempo ms (derived by hand)', () => {
  const view: EngineView = { order: 0, pattern: 0, row: 10, rows: 64, tick: 3, speed: 6, tempo: 125, globalVolume: 64, frames: 0, seconds: 0, ended: false, loopCount: 0, channels: [] };
  assert.equal(smoothRow(view, 999, false), 10.5);
  assert.equal(smoothRow(view, 10, true), 10 + 3.5 / 6);
  assert.equal(smoothRow(view, 1000, true), 10 + 4 / 6);
  assert.equal(smoothRow({ ...view, tick: 5 }, 30, true), 10.999);
});

test('a song paused inside a delayed row (EEx: the tick runs past the speed) holds at the end of that row', () => {
  const view: EngineView = { order: 0, pattern: 0, row: 0, rows: 64, tick: 17, speed: 6, tempo: 125, globalVolume: 64, frames: 0, seconds: 0, ended: false, loopCount: 0, channels: [] };
  assert.equal(smoothRow(view, 0, false), 0.999);
});

test('offsetRow has no row to walk to in a module with a pattern of no rows, and says so at once', { timeout: 2000 }, () => {
  const module = showcaseModuleOf('showcase-lead.xm');
  const hollow = { ...module, patterns: [{ rows: 0, cells: new Uint8Array(0) }, ...module.patterns.slice(1)] };
  assert.equal(offsetRow(hollow, 0, 0, 5, true), undefined);
  assert.equal(offsetRow(hollow, 0, 0, -5, true), undefined);
});

test(`seekRow, stepped one row at a time, lands where offsetRow lands, in either direction (seed ${SEED})`, () => {
  const seen = { forward: 0, back: 0, wrapped: 0, leftTheSong: 0 };
  const walks = fc.record({ orderSeed: fc.nat(), rowSeed: fc.nat(), steps: fc.integer({ min: 1, max: 200 }), forward: fc.boolean(), loops: fc.boolean(), nearTheEnd: fc.boolean() });
  fc.assert(
    fc.property(songs, walks, ({ value: module }, { orderSeed, rowSeed, steps, forward, loops, nearTheEnd }) => {
      const near = orderSeed % Math.min(2, module.orders.length);
      const order = !nearTheEnd ? orderSeed % module.orders.length : forward ? module.orders.length - 1 - near : near;
      const row = rowSeed % rowsOf(module, order);
      const step = forward ? 1 : -1;
      const cursor: RowCursor = { order, row, pattern: module.orders[order] ?? 0, rows: rowsOf(module, order) };
      let taken = 0;
      while (taken < steps && seekRow(module, cursor.order, cursor.row, step, loops, cursor, firstSong(module))) taken++;
      const there = offsetRow(module, order, row, step * steps, loops);
      if (taken < steps) {
        assert.equal(there, undefined);
        assert.equal(loops, false);
        seen.leftTheSong++;
        return;
      }
      assert.deepStrictEqual({ ...cursor }, there);
      if (forward) seen.forward++;
      else seen.back++;
      if (loops && offsetRow(module, order, row, step * steps, false) === undefined) seen.wrapped++;
    }),
    { seed: SEED, numRuns: 3000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 100, `only ${count} walks: ${kind}`);
});

test('a song\'s span: the first song from order 0 looping at the restart order, a later one from its first order', () => {
  const module = showcaseModuleOf('showcase-lead.xm');
  assert.deepEqual(songSpanOf(module, { seconds: 1, orderStarts: [0, 0.5] }, 0), { first: 0, restart: module.restartOrder });
  assert.deepEqual(songSpanOf(module, { seconds: 1, orderStarts: [undefined, undefined, 0, 0.4] }, 1), { first: 2, restart: 2 });
  const restarting = { ...module, restartOrder: 5 };
  const span = songSpanOf(restarting, { seconds: 1, orderStarts: [0, 0.5] }, 0);
  assert.deepEqual(span, { first: 0, restart: 5 });
  const last = restarting.orders.length - 1;
  const lastRows = restarting.patterns[restarting.orders[last] ?? 0]?.rows ?? 0;
  assert.equal(offsetRow(restarting, last, lastRows - 1, 1, true, span)?.order, 5, 'past the last order, looping: order 5');
});

test('a later song stored past an end code walks its own patterns, in the file\'s order, and starts over at its first', () => {
  const read = getShippedHost().openSong(multiSongS3m());
  if (!read.ok) return assert.fail('refused');
  let module: Module;
  try {
    module = read.value.facts().module;
  } finally {
    read.value.free();
  }
  assert.deepStrictEqual([module.orders, module.extraOrders?.orders], [[0, 1], [2, 3, 4, 5]], 'premise: songs 2 and 3 lie past the first song\'s list');
  const second: SongSpan = { first: 2, restart: 2 };
  const third: SongSpan = { first: 3, restart: 3 };
  const at = (order: number, row: number, offset: number, loops: boolean, song: SongSpan): object | undefined => {
    const there = offsetRow(module, order, row, offset, loops, song);
    return there === undefined ? undefined : { ...there };
  };
  assert.deepStrictEqual(at(3, 0, 0, false, third), { order: 3, row: 0, pattern: 3, rows: 64 }, 'its own pattern, not the first song\'s');
  assert.deepStrictEqual(at(3, 10, 64, false, third), { order: 4, row: 10, pattern: 4, rows: 64 });
  assert.deepStrictEqual(at(3, 10, 128, false, third), { order: 5, row: 10, pattern: 5, rows: 64 });
  assert.equal(at(5, 63, 1, false, third), undefined, 'it leaves the list after its last order');
  assert.deepStrictEqual(at(5, 63, 1, true, third), { order: 3, row: 0, pattern: 3, rows: 64 }, 'looping, it starts over');
  assert.equal(at(3, 0, -1, true, third), undefined, 'nothing before its first row, looping or not');
  assert.deepStrictEqual(at(4, 0, -1, false, third), { order: 3, row: 63, pattern: 3, rows: 64 });
  assert.equal(at(2, 63, 1, false, second), undefined, 'the second song ends at the end code after it');
  assert.deepStrictEqual(at(2, 63, 1, true, second), { order: 2, row: 0, pattern: 2, rows: 64 });
});

test('a later song walks the patterns its orders name, not those its order numbers would', () => {
  const read = getShippedHost().openSong(multiSongReorderedS3m());
  if (!read.ok) return assert.fail('refused');
  let module: Module;
  try {
    module = read.value.facts().module;
  } finally {
    read.value.free();
  }
  assert.deepStrictEqual(module.extraOrders?.orders, [4, 5, 2, 3], 'premise: the later songs\' patterns, in the file\'s order');
  const third: SongSpan = { first: 3, restart: 3 };
  const at = (order: number, row: number, offset: number, loops: boolean): object | undefined => {
    const there = offsetRow(module, order, row, offset, loops, third);
    return there === undefined ? undefined : { ...there };
  };
  assert.deepStrictEqual(at(3, 0, 0, false), { order: 3, row: 0, pattern: 5, rows: 64 }, 'order 3 plays pattern 5');
  assert.deepStrictEqual(at(3, 10, 64, false), { order: 4, row: 10, pattern: 2, rows: 64 }, 'order 4 plays pattern 2');
  assert.deepStrictEqual(at(4, 63, 1, false), { order: 5, row: 0, pattern: 3, rows: 64 }, 'order 5 plays pattern 3');
  assert.deepStrictEqual(at(5, 63, 1, true), { order: 3, row: 0, pattern: 5, rows: 64 }, 'looping, back to its first order');
  assert.deepStrictEqual(at(4, 0, -1, false), { order: 3, row: 63, pattern: 5, rows: 64 }, 'back into pattern 5');
});

test('seekRow leaves the cursor as it was when there is no row to land on', () => {
  const module = showcaseModuleOf('showcase-lead.xm');
  const cursor: RowCursor = { order: 3, row: 7, pattern: module.orders[3] ?? 0, rows: 64 };
  const before = { ...cursor };
  const song = firstSong(module);
  assert.equal(seekRow(module, 0, 0, -1, false, cursor, song), false);
  assert.equal(seekRow(module, module.orders.length - 1, 63, 1, false, cursor, song), false);
  assert.deepStrictEqual(cursor, before);
  assert.equal(seekRow(module, 0, 0, -1, true, cursor, song), true);
  assert.deepStrictEqual(cursor, { order: module.orders.length - 1, row: 63, pattern: module.orders.at(-1), rows: 64 });
});
