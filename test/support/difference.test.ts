import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isDeepStrictEqual } from 'node:util';
import fc from 'fast-check';
import { firstDifference } from './difference.ts';
import { showcaseModule } from './showcase-modules.ts';
import { getShippedHost } from './wasm-host.ts';

const value: fc.Arbitrary<unknown> = fc.letrec((tie) => ({
  any: fc.oneof(
    { depthSize: 'small' },
    fc.oneof(fc.integer({ min: -3, max: 3 }), fc.constantFrom(Number.NaN, -0, 0.5), fc.boolean(), fc.constant(undefined), fc.constant(null)),
    fc.constantFrom('', 'a', 'b'),
    fc.array(tie('any'), { maxLength: 3 }),
    fc.dictionary(fc.constantFrom('a', 'b', 'c'), tie('any'), { maxKeys: 3, noNullPrototype: true }),
    fc.array(fc.integer({ min: 0, max: 2 }), { maxLength: 4 }).map((items) => Uint8Array.from(items)),
    fc.array(fc.constantFrom(0, -0, 0.5, Number.NaN), { maxLength: 4 }).map((items) => Float32Array.from(items)),
  ),
})).any;

test('firstDifference finds a difference exactly when util.isDeepStrictEqual finds the values unequal', () => {
  const pair = value.chain((first) => fc.tuple(fc.constant(first), fc.oneof(fc.constant(structuredClone(first)), value)));
  const verdicts = new Set<string>();
  fc.assert(
    fc.property(pair, ([actual, expected]) => {
      const equal = isDeepStrictEqual(actual, expected);
      verdicts.add(String(equal));
      assert.equal(firstDifference(actual, expected) === undefined, equal);
    }),
    { seed: 20_261_113, numRuns: 2000 },
  );
  assert.deepStrictEqual([...verdicts].sort(), ['false', 'true']);
});

test('firstDifference names the path and both values of the first difference', () => {
  assert.equal(firstDifference({ a: [1, { b: 2 }] }, { a: [1, { b: 3 }] }), '$.a[1].b: 2, expected 3');
  assert.equal(firstDifference({ a: undefined }, {}), '$.a: undefined, expected no such key');
  assert.equal(firstDifference({}, { a: undefined }), '$.a: missing, expected undefined');
  assert.equal(firstDifference([1, 2], [1, 2, 3]), '$.length: 2, expected 3');
  assert.equal(firstDifference(Float32Array.of(0, 0.5), Float32Array.of(0, 0.25)), '$[1]: 0.5, expected 0.25');
  assert.equal(firstDifference(Uint8Array.of(1), [1]), '$: a Uint8Array, expected a Array');
  assert.equal(firstDifference({ s: 'x' }, { s: 'y' }), '$.s: "x", expected "y"');
  assert.equal(firstDifference([-0], [0]), '$[0]: -0, expected 0');
  assert.equal(firstDifference({ a: [Number.NaN] }, { a: [Number.NaN] }), undefined);
});

test('a parse differing in one sample frame is named in a line, not a diff of every frame', () => {
  const bytes = showcaseModule('showcase-lead.xm');
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let at = 60 + view.getUint32(60, true);
  const patterns = view.getUint16(70, true);
  for (let i = 0; i < patterns; i++) at += view.getUint32(at, true) + view.getUint16(at + 7, true);
  // Skip instrument header + sample headers to reach sample 0's 8-bit delta data.
  const dataStart = at + view.getUint32(at, true) + view.getUint16(at + 27, true) * view.getUint32(at + 29, true);
  const changed = bytes.slice();
  changed[dataStart + 10] = ((changed[dataStart + 10] ?? 0) + 1) & 0xff;
  const open = (input: Uint8Array): unknown => {
    const opened = getShippedHost().openSong(input);
    if (!opened.ok) assert.fail(`refused: ${JSON.stringify(opened.error)}`);
    try {
      return opened.value.facts();
    } finally {
      opened.value.free();
    }
  };
  const difference = firstDifference(open(changed), open(bytes));
  // Delta decoding propagates the edit to all later frames; frame 10 is the first.
  assert.match(difference ?? '', /^\$\.module\.instruments\[0\]\.samples\[0\]\.data\[10\]: -?[\d.]+, expected -?[\d.]+$/);
});
