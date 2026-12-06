import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { entryOf, EVERY_FILE_FAILURE } from '../../../../test/support/fixtures.ts';
import { unreachable } from '../result.ts';
import {
  append,
  EMPTY_PLAYLIST,
  entryId,
  following,
  move,
  remove,
  REPEATS,
  select,
  withInfo,
  withRepeat,
  withShuffle,
  type Cause,
  type Entry,
  type EntryId,
  type EntryInfo,
  type Playlist,
  type Repeat,
} from './playlist.ts';

const SEED = 20261113;
const RUNS = 300;

type Arbitraries<T extends { readonly kind: string }> = { readonly [K in T['kind']]: fc.Arbitrary<Extract<T, { readonly kind: K }>> };

const CAUSES = Object.values({ user: 'user', end: 'end' } satisfies { readonly [C in Cause]: C });
const STEPS: readonly (1 | -1)[] = [1, -1];
type ShuffleState = 'off' | 'on';
const SHUFFLE_STATES: readonly ShuffleState[] = ['off', 'on'];

const INFOS: Arbitraries<EntryInfo> = {
  pending: fc.constant({ kind: 'pending' }),
  ready: fc
    .record({ title: fc.string({ maxLength: 12 }), channels: fc.integer({ min: 1, max: 32 }), seconds: fc.integer({ min: 0, max: 3600 }) })
    .map(({ title, channels, seconds }) => ({ kind: 'ready', title, channels, seconds })),
  failed: fc.constantFrom(...EVERY_FILE_FAILURE).map((failure) => ({ kind: 'failed', failure })),
};
const infos: fc.Arbitrary<EntryInfo> = fc.oneof(...Object.values(INFOS));

function entriesWith(ids: readonly EntryId[]): fc.Arbitrary<Entry[]> {
  return fc.tuple(...ids.map((id) => infos.map((info) => entryOf(id, info))));
}

interface Shape {
  readonly minEntries: number;
  readonly shuffle: ShuffleState | 'either';
  readonly current: 'some' | 'none' | 'either';
}

function playlists(shape: Shape): fc.Arbitrary<Playlist> {
  return fc.uniqueArray(fc.integer({ min: 1, max: 999 }), { minLength: shape.minEntries, maxLength: 12 }).chain((numbers) => {
    const ids = numbers.map((number) => entryId(number));
    const permutation = fc.shuffledSubarray(ids, { minLength: ids.length, maxLength: ids.length });
    const some = ids.length === 0 ? fc.constant(undefined) : fc.constantFrom(...ids);
    // fast-check 4 can emit null-prototype records, which deepStrictEqual rejects against literals.
    return fc.record(
      {
        entries: entriesWith(ids),
        current: { some, none: fc.constant(undefined), either: fc.option(some, { nil: undefined }) }[shape.current],
        repeat: fc.constantFrom(...REPEATS),
        shuffle: { on: permutation, off: fc.constant(undefined), either: fc.option(permutation, { nil: undefined }) }[shape.shuffle],
      },
      { noNullPrototype: true },
    );
  });
}

const batches: fc.Arbitrary<Entry[]> = fc
  .uniqueArray(fc.integer({ min: 1000, max: 1999 }), { minLength: 1, maxLength: 6 })
  .chain((numbers) => entriesWith(numbers.map((number) => entryId(number))));

const seeds = fc.integer();

function idsOf(list: Playlist): EntryId[] {
  return list.entries.map((entry) => entry.id);
}

function sorted(ids: readonly EntryId[]): EntryId[] {
  return ids.toSorted((left, right) => left - right);
}

function playOrder(list: Playlist): readonly EntryId[] {
  return list.shuffle ?? idsOf(list);
}

function firstAndLast(list: Playlist): { readonly first: EntryId; readonly last: EntryId } {
  const order = playOrder(list);
  const first = order[0];
  const last = order.at(-1);
  assert.ok(first !== undefined && last !== undefined, 'the premise: a playlist with entries');
  return { first, last };
}

for (const shuffle of SHUFFLE_STATES) {
  test(`append then remove of the same ids gives the playlist back, shuffle ${shuffle} (seed ${SEED})`, () => {
    fc.assert(
      fc.property(playlists({ minEntries: 0, shuffle, current: 'either' }), batches, seeds, (list, batch, seed) => {
        const appended = append(list, batch, seed);
        assert.deepEqual(appended.entries, [...list.entries, ...batch], 'the batch goes to the end of the display order');
        assert.deepEqual(remove(appended, batch.map((entry) => entry.id)), list);
      }),
      { seed: SEED, numRuns: RUNS },
    );
  });
}

test(`while shuffled, appended ids join the play order after the current entry and the rest keep their order (seed ${SEED})`, () => {
  const reached = new Set<string>();
  fc.assert(
    fc.property(playlists({ minEntries: 1, shuffle: 'on', current: 'either' }), batches, seeds, (list, batch, seed) => {
      const before = playOrder(list);
      const appended = append(list, batch, seed);
      assert.deepEqual(append(list, batch, seed), appended, 'the same seed places them alike');
      const after = appended.shuffle;
      assert.ok(after !== undefined, 'shuffle stays on');
      const played = list.current === undefined ? 0 : before.indexOf(list.current) + 1;
      const fresh = new Set(batch.map((entry) => entry.id));
      assert.deepEqual(after.slice(0, played), before.slice(0, played), 'what has played, up to the current entry, stays put');
      assert.deepEqual(
        after.filter((id) => !fresh.has(id)),
        before,
        'the ids already there keep their order',
      );
      assert.deepEqual(sorted(after), sorted([...before, ...fresh]), 'the play order holds every id once');
      const upcoming = after.slice(played).map((id) => (fresh.has(id) ? 'n' : 'o')).join('');
      if (list.current === undefined) reached.add('nothing current');
      else if (upcoming.includes('o')) {
        if (upcoming.startsWith('n')) reached.add('an added id right after the current entry');
        if (upcoming.endsWith('n')) reached.add('an added id at the end');
        if (/o.*n.*o/.test(upcoming)) reached.add('an added id among those still to come');
      }
    }),
    { seed: SEED, numRuns: RUNS },
  );
  assert.deepEqual(
    [...reached].sort(),
    ['an added id among those still to come', 'an added id at the end', 'an added id right after the current entry', 'nothing current'],
  );
});

test('appending a large batch while shuffled preserves played prefix and upcoming order in linear time', () => {
  const initial = Array.from({ length: 5000 }, (_, i) => entryOf(i + 1, { kind: 'pending' }));
  const batch = Array.from({ length: 5000 }, (_, i) => entryOf(5001 + i, { kind: 'pending' }));
  const shuffled = withShuffle(select(append(EMPTY_PLAYLIST, initial, SEED), entryId(2500)), true, SEED);
  assert.ok(shuffled.shuffle !== undefined);
  const before = shuffled.shuffle;
  const appended = append(shuffled, batch, SEED + 1);
  const after = appended.shuffle;
  assert.ok(after !== undefined);
  assert.equal(after.length, 10000);
  const played = before.indexOf(entryId(2500)) + 1;
  assert.deepEqual(after.slice(0, played), before.slice(0, played));
  const fresh = new Set(batch.map((entry) => entry.id));
  assert.deepEqual(after.filter((id) => !fresh.has(id)), before);
  assert.equal(new Set(after).size, 10000);
});

test(`append refuses an id the playlist holds, or one given twice (seed ${SEED})`, () => {
  fc.assert(
    fc.property(playlists({ minEntries: 1, shuffle: 'either', current: 'either' }), batches, seeds, (list, batch, seed) => {
      const { first } = firstAndLast(list);
      assert.throws(() => append(list, [...batch, entryOf(first, { kind: 'pending' })], seed), /already in the playlist/);
      const [added] = batch;
      assert.ok(added !== undefined);
      assert.throws(() => append(list, [...batch, added], seed), /already in the playlist/);
      assert.deepEqual(append(list, [], seed), list, 'nothing to add changes nothing');
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`move permutes the display order, lands the entry at the clamped index and changes nothing else (seed ${SEED})`, () => {
  const reached = new Set<string>();
  fc.assert(
    fc.property(
      playlists({ minEntries: 1, shuffle: 'either', current: 'either' }),
      fc.nat(),
      fc.integer({ min: -20, max: 40 }),
      (list, pick, toIndex) => {
        const from = pick % list.entries.length;
        const id = idsOf(list)[from];
        assert.ok(id !== undefined);
        const moved = move(list, id, toIndex);
        const last = list.entries.length - 1;
        reached.add(toIndex < 0 ? 'below the range' : toIndex > last ? 'above the range' : 'in range');
        const byId = (left: Entry, right: Entry): number => left.id - right.id;
        assert.deepEqual(moved.entries.toSorted(byId), list.entries.toSorted(byId), 'the same entries');
        assert.equal(idsOf(moved).indexOf(id), Math.min(Math.max(toIndex, 0), last), 'at the clamped index');
        assert.deepEqual(
          moved.entries.filter((entry) => entry.id !== id),
          list.entries.filter((entry) => entry.id !== id),
          'the others in their order',
        );
        assert.deepEqual({ ...moved, entries: list.entries }, list, 'nothing but the display order changes');
        assert.deepEqual(move(list, id, from), list, 'moving to its own index changes nothing');
      },
    ),
    { seed: SEED, numRuns: RUNS },
  );
  assert.deepEqual([...reached].sort(), ['above the range', 'below the range', 'in range']);
});

test('move of an id the playlist does not hold changes nothing; an index that is not an integer is a bug', () => {
  const list = append(EMPTY_PLAYLIST, [1, 2, 3].map((number) => entryOf(number, { kind: 'pending' })), SEED);
  assert.deepEqual(move(list, entryId(4), 0), list);
  for (const toIndex of [0.5, Number.NaN, Number.POSITIVE_INFINITY]) {
    assert.throws(() => move(list, entryId(1), toIndex), /a playlist index is an integer/, `index ${toIndex}`);
  }
});

test(`following: a song that ends under repeat 'one' gives the current entry again (seed ${SEED})`, () => {
  fc.assert(
    fc.property(playlists({ minEntries: 1, shuffle: 'either', current: 'some' }), fc.constantFrom(...STEPS), (list, step) => {
      assert.ok(list.current !== undefined, 'the premise: a current entry');
      assert.equal(following(withRepeat(list, 'one'), step, 'end'), list.current);
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`following: past the last (step 1) or first (step -1) in play order, repeat 'all' wraps and the others find nothing (seed ${SEED})`, () => {
  fc.assert(
    fc.property(playlists({ minEntries: 1, shuffle: 'either', current: 'either' }), (list) => {
      const { first, last } = firstAndLast(list);
      const atLast = (repeat: Repeat): Playlist => withRepeat(select(list, last), repeat);
      const atFirst = (repeat: Repeat): Playlist => withRepeat(select(list, first), repeat);
      for (const cause of CAUSES) {
        assert.equal(following(atLast('off'), 1, cause), undefined);
        assert.equal(following(atFirst('off'), -1, cause), undefined);
        assert.equal(following(atLast('all'), 1, cause), first);
        assert.equal(following(atFirst('all'), -1, cause), last);
      }
      assert.equal(following(atLast('one'), 1, 'user'), undefined);
      assert.equal(following(atFirst('one'), -1, 'user'), undefined);
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`following: with shuffle on, a step goes to the neighbor in the shuffle order (seed ${SEED})`, () => {
  let unlikeDisplay = 0;
  fc.assert(
    fc.property(playlists({ minEntries: 2, shuffle: 'on', current: 'either' }), fc.constantFrom(...REPEATS), (list, repeat) => {
      const order = playOrder(list);
      if (order.join() !== idsOf(list).join()) unlikeDisplay += 1;
      for (const [position, id] of order.entries()) {
        const at = withRepeat(select(list, id), repeat);
        if (position + 1 < order.length) assert.equal(following(at, 1, 'user'), order[position + 1]);
        if (position > 0) assert.equal(following(at, -1, 'user'), order[position - 1]);
      }
    }),
    { seed: SEED, numRuns: RUNS },
  );
  assert.ok(unlikeDisplay >= RUNS / 2, `${unlikeDisplay} of ${RUNS} shuffle orders differ from the display order`);
});

for (const shuffle of SHUFFLE_STATES) {
  test(`following: under repeat 'all', steps from the start visit every entry once, then the start again, shuffle ${shuffle} (seed ${SEED})`, () => {
    fc.assert(
      fc.property(playlists({ minEntries: 1, shuffle, current: 'either' }), fc.constantFrom(...STEPS), (list, step) => {
        let at = withRepeat(list, 'all');
        if (at.current === undefined) {
          const entered = following(at, step, 'user');
          const { first, last } = firstAndLast(list);
          assert.equal(entered, step === 1 ? first : last, 'with nothing current, the first in the step\'s direction');
          at = select(at, entered);
        }
        const start = at.current;
        const visited: EntryId[] = [];
        for (let round = 0; round < list.entries.length; round += 1) {
          const next = following(at, step, 'user');
          assert.ok(next !== undefined, 'repeat all never runs out');
          visited.push(next);
          at = select(at, next);
        }
        assert.equal(visited.at(-1), start, 'back at the start after one round');
        assert.deepEqual(sorted(visited), sorted(idsOf(list)), 'every entry exactly once');
      }),
      { seed: SEED, numRuns: RUNS },
    );
  });
}

test(`following with nothing current: the first (step 1) or the last (step -1) in play order (seed ${SEED})`, () => {
  fc.assert(
    fc.property(playlists({ minEntries: 1, shuffle: 'either', current: 'none' }), (list) => {
      const { first, last } = firstAndLast(list);
      for (const repeat of REPEATS) {
        for (const cause of CAUSES) {
          if (repeat === 'one' && cause === 'end') continue;
          assert.equal(following(withRepeat(list, repeat), 1, cause), first);
          assert.equal(following(withRepeat(list, repeat), -1, cause), last);
        }
      }
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test("following: a song's end under repeat 'one' with nothing current finds nothing; an empty playlist finds nothing", () => {
  const list = withRepeat(append(EMPTY_PLAYLIST, [entryOf(1, { kind: 'pending' })], SEED), 'one');
  for (const step of STEPS) assert.equal(following(list, step, 'end'), undefined);
  for (const empty of [EMPTY_PLAYLIST, withShuffle(EMPTY_PLAYLIST, true, SEED)]) {
    for (const repeat of REPEATS) {
      for (const step of STEPS) {
        for (const cause of CAUSES) assert.equal(following(withRepeat(empty, repeat), step, cause), undefined);
      }
    }
  }
});

test(`remove drops the named entries from the display and play orders, ignores the rest, and clears a removed current (seed ${SEED})`, () => {
  fc.assert(
    fc.property(
      playlists({ minEntries: 0, shuffle: 'either', current: 'either' }),
      fc.uniqueArray(fc.integer({ min: 1, max: 1999 }), { maxLength: 8 }),
      (list, numbers) => {
        const gone = new Set(numbers.map((number) => entryId(number)));
        const next = remove(list, [...gone]);
        assert.deepEqual(next.entries, list.entries.filter((entry) => !gone.has(entry.id)));
        assert.deepEqual(next.shuffle, list.shuffle?.filter((id) => !gone.has(id)));
        assert.equal(next.current, list.current !== undefined && gone.has(list.current) ? undefined : list.current);
        assert.equal(next.repeat, list.repeat);
      },
    ),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`select makes an entry current and changes nothing else; an id the playlist does not hold is a bug (seed ${SEED})`, () => {
  fc.assert(
    fc.property(playlists({ minEntries: 1, shuffle: 'either', current: 'either' }), fc.nat(), (list, pick) => {
      const id = idsOf(list)[pick % list.entries.length];
      assert.ok(id !== undefined);
      assert.deepEqual(select(list, id), { ...list, current: id });
      assert.throws(() => select(list, entryId(1000)), /is not in the playlist/);
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`withInfo replaces one entry's info and nothing else; an id the playlist does not hold changes nothing (seed ${SEED})`, () => {
  fc.assert(
    fc.property(playlists({ minEntries: 1, shuffle: 'either', current: 'either' }), fc.nat(), infos, (list, pick, info) => {
      const id = idsOf(list)[pick % list.entries.length];
      assert.ok(id !== undefined);
      const next = withInfo(list, id, info);
      assert.deepEqual(next, { ...list, entries: list.entries.map((entry) => (entry.id === id ? { ...entry, info } : entry)) });
      assert.deepEqual(withInfo(list, entryId(1000), info), list);
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`withRepeat sets the repeat mode and nothing else (seed ${SEED})`, () => {
  fc.assert(
    fc.property(playlists({ minEntries: 0, shuffle: 'either', current: 'either' }), fc.constantFrom(...REPEATS), (list, repeat) => {
      assert.deepEqual(withRepeat(list, repeat), { ...list, repeat });
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`withShuffle on puts the current entry first and shuffles the rest by the seed; off drops the order (seed ${SEED})`, () => {
  const orders = new Map<string, Set<string>>();
  fc.assert(
    fc.property(playlists({ minEntries: 0, shuffle: 'either', current: 'either' }), seeds, (list, seed) => {
      const on = withShuffle(list, true, seed);
      assert.ok(on.shuffle !== undefined);
      assert.deepEqual({ ...on, shuffle: list.shuffle }, list, 'nothing but the play order changes');
      assert.deepEqual(sorted(on.shuffle), sorted(idsOf(list)), 'a permutation of the ids');
      if (list.current !== undefined) assert.equal(on.shuffle[0], list.current, 'the current entry first');
      assert.deepEqual(withShuffle(on, true, seed), on, 'the same seed gives the same order, also when shuffle is on');
      assert.deepEqual(withShuffle(list, false, seed), { ...list, shuffle: undefined });
      const key = `${idsOf(list).join()} / ${String(list.current)}`;
      orders.set(key, (orders.get(key) ?? new Set<string>()).add(on.shuffle.join()));
    }),
    { seed: SEED, numRuns: RUNS },
  );
  const list = append(EMPTY_PLAYLIST, [1, 2, 3, 4, 5, 6, 7, 8].map((number) => entryOf(number, { kind: 'pending' })), SEED);
  const current = select(list, entryId(5));
  const seen = new Set(Array.from({ length: 20 }, (_, index) => withShuffle(current, true, SEED + index).shuffle?.join()));
  assert.ok(seen.size >= 2, `${seen.size} different orders from 20 seeds`);
});

test('entryId takes a positive safe integer and refuses anything else', () => {
  assert.equal(entryId(1), 1);
  assert.equal(entryId(Number.MAX_SAFE_INTEGER), Number.MAX_SAFE_INTEGER);
  for (const value of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 2 ** 53]) {
    assert.throws(() => entryId(value), /an entry id is a positive safe integer/, `value ${value}`);
  }
});

interface Pick {
  readonly known: boolean;
  readonly index: number;
}

type Op =
  | { readonly kind: 'append'; readonly count: number; readonly reuse: boolean; readonly seed: number }
  | { readonly kind: 'remove'; readonly picks: readonly Pick[] }
  | { readonly kind: 'move'; readonly pick: Pick; readonly toIndex: number }
  | { readonly kind: 'select'; readonly pick: Pick }
  | { readonly kind: 'withInfo'; readonly pick: Pick; readonly info: EntryInfo }
  | { readonly kind: 'withRepeat'; readonly repeat: Repeat }
  | { readonly kind: 'withShuffle'; readonly on: boolean; readonly seed: number }
  | { readonly kind: 'following'; readonly step: 1 | -1; readonly cause: Cause };

const picks: fc.Arbitrary<Pick> = fc.record({ known: fc.boolean(), index: fc.nat({ max: 99 }) });

const OPS: { readonly [K in Op['kind']]: { readonly weight: number; readonly arbitrary: fc.Arbitrary<Extract<Op, { readonly kind: K }>> } } = {
  append: {
    weight: 8,
    arbitrary: fc
      .record({ count: fc.integer({ min: 0, max: 5 }), reuse: fc.integer({ min: 0, max: 7 }), seed: seeds })
      .map(({ count, reuse, seed }) => ({ kind: 'append', count, reuse: reuse === 0, seed })),
  },
  remove: { weight: 3, arbitrary: fc.array(picks, { minLength: 1, maxLength: 3 }).map((chosen) => ({ kind: 'remove', picks: chosen })) },
  move: {
    weight: 3,
    arbitrary: fc.record({ pick: picks, toIndex: fc.integer({ min: -3, max: 30 }) }).map(({ pick, toIndex }) => ({ kind: 'move', pick, toIndex })),
  },
  select: { weight: 3, arbitrary: picks.map((pick) => ({ kind: 'select', pick })) },
  withInfo: { weight: 3, arbitrary: fc.record({ pick: picks, info: infos }).map(({ pick, info }) => ({ kind: 'withInfo', pick, info })) },
  withRepeat: { weight: 2, arbitrary: fc.constantFrom(...REPEATS).map((repeat) => ({ kind: 'withRepeat', repeat })) },
  withShuffle: { weight: 3, arbitrary: fc.record({ on: fc.boolean(), seed: seeds }).map(({ on, seed }) => ({ kind: 'withShuffle', on, seed })) },
  following: {
    weight: 6,
    arbitrary: fc
      .record({ step: fc.constantFrom(...STEPS), cause: fc.constantFrom(...CAUSES) })
      .map(({ step, cause }) => ({ kind: 'following', step, cause })),
  },
};
const ops: fc.Arbitrary<Op> = fc.oneof(...Object.values(OPS));

interface Walk {
  readonly list: Playlist;
  readonly minted: number;
  readonly retired: readonly EntryId[];
}

type Held = 'held' | 'removed meanwhile' | 'never minted';

function choose(walk: Walk, pick: Pick): { readonly id: EntryId; readonly held: Held } {
  const { entries } = walk.list;
  if (pick.known && entries.length > 0) {
    const entry = entries[pick.index % entries.length];
    assert.ok(entry !== undefined);
    return { id: entry.id, held: 'held' };
  }
  const retired = walk.retired[pick.index % Math.max(walk.retired.length, 1)];
  if (pick.index % 2 === 0 && retired !== undefined) return { id: retired, held: 'removed meanwhile' };
  return { id: entryId(1_000_000 + pick.index), held: 'never minted' };
}

function stepWalk(walk: Walk, op: Op, reached: Set<string>): Walk {
  const { list } = walk;
  switch (op.kind) {
    case 'append': {
      const [used] = list.entries;
      if (op.reuse && used !== undefined) {
        assert.throws(() => append(list, [entryOf(used.id, { kind: 'pending' })], op.seed), /already in the playlist/);
        reached.add('append of an id in use throws');
        return walk;
      }
      const batch = Array.from({ length: op.count }, (_, offset) => entryOf(walk.minted + 1 + offset, { kind: 'pending' }));
      if (list.shuffle !== undefined && list.current !== undefined && op.count > 0) reached.add('append while shuffled after a current entry');
      return { ...walk, list: append(list, batch, op.seed), minted: walk.minted + op.count };
    }
    case 'remove': {
      const chosen = op.picks.map((pick) => choose(walk, pick));
      const removed = new Set(chosen.filter(({ held }) => held === 'held').map(({ id }) => id));
      for (const { held } of chosen) if (held !== 'held') reached.add(`remove ignores an id ${held}`);
      const next = remove(list, chosen.map(({ id }) => id));
      assert.deepEqual(idsOf(next), idsOf(list).filter((id) => !removed.has(id)), 'ids it does not hold are ignored');
      if (list.current !== undefined && removed.has(list.current)) reached.add('remove of the current entry');
      return { ...walk, list: next, retired: [...walk.retired, ...removed] };
    }
    case 'move': {
      const { id, held } = choose(walk, op.pick);
      const next = move(list, id, op.toIndex);
      if (held !== 'held') {
        assert.deepEqual(next, list, 'an id it does not hold leaves it unchanged');
        reached.add(`move ignores an id ${held}`);
      } else if (op.toIndex < 0 || op.toIndex >= list.entries.length) reached.add('move to a clamped index');
      return { ...walk, list: next };
    }
    case 'select': {
      const { id, held } = choose(walk, op.pick);
      if (held !== 'held') {
        assert.throws(() => select(list, id), /is not in the playlist/);
        reached.add(`select of an id ${held} throws`);
        return walk;
      }
      reached.add('select');
      return { ...walk, list: select(list, id) };
    }
    case 'withInfo': {
      const { id, held } = choose(walk, op.pick);
      const next = withInfo(list, id, op.info);
      if (held !== 'held') {
        assert.deepEqual(next, list, 'an id it does not hold leaves it unchanged');
        reached.add(`withInfo ignores an id ${held}`);
      } else reached.add('withInfo');
      return { ...walk, list: next };
    }
    case 'withRepeat':
      reached.add(`withRepeat ${op.repeat}`);
      return { ...walk, list: withRepeat(list, op.repeat) };
    case 'withShuffle':
      reached.add(op.on ? 'withShuffle on' : 'withShuffle off');
      return { ...walk, list: withShuffle(list, op.on, op.seed) };
    case 'following': {
      const next = following(list, op.step, op.cause);
      if (next === undefined) {
        reached.add('following finds nothing');
        return walk;
      }
      reached.add(next === list.current ? 'following stays' : 'following moves on');
      return { ...walk, list: select(list, next) };
    }
    default:
      return unreachable(op);
  }
}

function assertInvariants(list: Playlist): void {
  const ids = idsOf(list);
  assert.equal(new Set(ids).size, ids.length, 'ids are unique');
  if (list.current !== undefined) assert.ok(ids.includes(list.current), 'the current entry is one of the entries');
  if (list.shuffle !== undefined) assert.deepEqual(sorted(list.shuffle), sorted(ids), 'the shuffle order is a permutation of the ids');
}

const EXPECTED_REACHED = [
  'append of an id in use throws',
  'append while shuffled after a current entry',
  'following finds nothing',
  'following moves on',
  'following stays',
  'move ignores an id never minted',
  'move ignores an id removed meanwhile',
  'move to a clamped index',
  'remove ignores an id never minted',
  'remove ignores an id removed meanwhile',
  'remove of the current entry',
  'select',
  'select of an id never minted throws',
  'select of an id removed meanwhile throws',
  'withInfo',
  'withInfo ignores an id never minted',
  'withInfo ignores an id removed meanwhile',
  'withRepeat all',
  'withRepeat off',
  'withRepeat one',
  'withShuffle off',
  'withShuffle on',
];

const WALKS = 300;
const WALK_STEPS = 50;

test(`${WALKS} seeded random walks of ${WALK_STEPS} operations keep ids unique, current held and shuffle a permutation (seed ${SEED})`, () => {
  const reached = new Set<string>();
  let longest = 0;
  let longestShuffled = 0;
  fc.assert(
    fc.property(fc.array(ops, { minLength: WALK_STEPS, maxLength: WALK_STEPS }), (walkOps) => {
      let walk: Walk = { list: EMPTY_PLAYLIST, minted: 0, retired: [] };
      for (const op of walkOps) {
        walk = stepWalk(walk, op, reached);
        assertInvariants(walk.list);
        longest = Math.max(longest, walk.list.entries.length);
        if (walk.list.shuffle !== undefined) longestShuffled = Math.max(longestShuffled, walk.list.entries.length);
      }
    }),
    { seed: SEED, numRuns: WALKS },
  );
  assert.ok(longest >= 10, `the longest list held ${longest} entries`);
  assert.ok(longestShuffled >= 10, `the longest shuffled list held ${longestShuffled} entries`);
  assert.deepEqual(EXPECTED_REACHED.filter((label) => !reached.has(label)), [], 'the walks never reached these');
});
