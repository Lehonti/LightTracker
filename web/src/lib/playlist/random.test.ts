import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { shuffled } from './random.ts';

const SEED = 20261113;
const RUNS = 500;

function counts<T>(items: readonly T[]): Map<T, number> {
  const tally = new Map<T, number>();
  for (const item of items) tally.set(item, (tally.get(item) ?? 0) + 1);
  return tally;
}

const seeds = fc.oneof(fc.integer(), fc.maxSafeInteger(), fc.integer({ min: Number.MIN_SAFE_INTEGER, max: 0 }));
// Include undefined elements because T may contain undefined.
const lists = fc.array(fc.option(fc.integer({ min: -4, max: 4 }), { nil: undefined }), { maxLength: 40 });

test(`shuffled is a permutation of its items for every seed, and leaves them untouched (seed ${SEED})`, () => {
  fc.assert(
    fc.property(lists, seeds, (items, seed) => {
      const before = [...items];
      const order = shuffled(items, seed);
      assert.equal(order.length, items.length);
      assert.deepEqual(counts(order), counts(items));
      assert.deepEqual(items, before);
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`shuffled gives the same order for the same seed (seed ${SEED})`, () => {
  fc.assert(
    fc.property(lists, seeds, (items, seed) => {
      assert.deepEqual(shuffled([...items], seed), shuffled(items, seed));
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test('shuffled gives at least two different orders of 8 items among 20 seeds', () => {
  const items = [1, 2, 3, 4, 5, 6, 7, 8];
  const orders = new Set(Array.from({ length: 20 }, (_, index) => shuffled(items, SEED + index).join(',')));
  assert.ok(orders.size >= 2, `${orders.size} different orders`);
});

test('shuffled gives each order of 3 items to about a sixth of 60 000 consecutive seeds', () => {
  // Binomial(60_000, 1/6): mean 10_000, sd 91.3; 6-sigma bound catches Sattolo and naive-swap bias.
  const seedsTried = 60_000;
  const tally = counts(Array.from({ length: seedsTried }, (_, index) => shuffled(['a', 'b', 'c'], SEED + index).join('')));
  assert.deepEqual([...tally.keys()].sort(), ['abc', 'acb', 'bac', 'bca', 'cab', 'cba']);
  for (const [order, seen] of tally) assert.ok(Math.abs(seen - seedsTried / 6) <= 6 * 91.3, `${order}: ${seen} of ${seedsTried}`);
});

test('a seed that is not a safe integer is refused', () => {
  for (const seed of [0.5, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, 2 ** 53]) {
    assert.throws(() => shuffled([1, 2, 3], seed), /a shuffle seed is a safe integer/, `seed ${seed}`);
  }
});

// Reference SplitMix32 from bryc/code jshash/PRNGs.md (final line split to satisfy unused-assignment lint).
function publishedSplitmix32(a: number): () => number {
  return function () {
    a |= 0; a = a + 0x9e3779b9 | 0;
    let t = a ^ a >>> 15; t = Math.imul(t, 0x85ebca6b);
    t = t ^ t >>> 13; t = Math.imul(t, 0xc2b2ae35);
    t = t ^ t >>> 16;
    return (t >>> 0) / 4294967296;
  };
}

function textbookShuffle(length: number, seed: number): number[] {
  const draw = publishedSplitmix32(seed);
  const result: number[] = [];
  for (let index = 0; index < length; index += 1) {
    const slot = Math.floor(draw() * (index + 1));
    if (slot !== index) {
      const displaced = result[slot];
      if (displaced === undefined) throw new Error(`slot ${slot} is empty at item ${index}`);
      result[index] = displaced;
    }
    result[slot] = index;
  }
  return result;
}

test(`shuffled is the textbook inside-out Fisher–Yates shuffle driven by the published SplitMix32 (seed ${SEED})`, () => {
  fc.assert(
    fc.property(fc.nat({ max: 64 }), seeds, (length, seed) => {
      assert.deepEqual(shuffled(Array.from({ length }, (_, index) => index), seed), textbookShuffle(length, seed));
    }),
    { seed: SEED, numRuns: RUNS },
  );
});
