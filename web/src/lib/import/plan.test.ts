import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { MODULE_EXTENSIONS } from '../formats.ts';
import { MODULE_MAX_BYTES } from '../module.ts';
import { MAX_IMPORT_FILES, planImport, type Candidate } from './plan.ts';

const file = (path: string, bytes: number): Candidate => ({ name: path.split('/').at(-1) ?? path, path, bytes });

test('a module is named by the extension of a format the player reads, in any case, and has a name before it', () => {
  const accepts = (name: string): boolean => planImport([file(name, 1)]).accepted.length === 1;
  assert.deepEqual(
    ['a.xm', 'A.XM', 'song.Xm', 'b.s3m', 'B.S3M', 'c.mod', 'C.MOD', 'd.it', 'D.IT', '.xm', '.s3m', 'a.xm.txt', 'a.mptm', 'xm', 's3m', 'readme'].map(accepts),
    [true, true, true, true, true, true, true, true, true, false, false, false, false, false, false, false],
  );
});

test('reading order puts track 2 before track 10, folders by name, case aside', () => {
  const plan = planImport([file('B/track10.xm', 1), file('b/Track2.xm', 1), file('a/z.xm', 1), file('a/notes.txt', 1)]);
  assert.deepEqual(plan.accepted.map((candidate) => candidate.path), ['a/z.xm', 'b/Track2.xm', 'B/track10.xm']);
  assert.equal(plan.notModules, 1);
  // NFD/NFC-equivalent prefixes must not invert the case tiebreaker.
  const nfcTie = planImport([file('cafe\u0301a.xm', 1), file('caf\u00e9A.xm', 1)]);
  assert.deepEqual(nfcTie.accepted.map((candidate) => candidate.path), ['caf\u00e9A.xm', 'cafe\u0301a.xm']);
});

test('a module larger than any the parser reads is counted, not kept', () => {
  const plan = planImport([file('big.xm', MODULE_MAX_BYTES + 1), file('fits.xm', MODULE_MAX_BYTES)]);
  assert.deepEqual(plan.accepted.map((candidate) => candidate.path), ['fits.xm']);
  assert.equal(plan.tooLarge, 1);
});

test('an import keeps at most MAX_IMPORT_FILES and counts the rest, respecting remaining room', () => {
  const many = Array.from({ length: MAX_IMPORT_FILES + 7 }, (_, index) => file(`f/${index}.xm`, 10));
  const plan = planImport(many);
  assert.equal(plan.accepted.length, MAX_IMPORT_FILES);
  assert.equal(plan.overLimit, 7);
  assert.equal(plan.accepted.at(-1)?.path, `f/${MAX_IMPORT_FILES - 1}.xm`, 'the first files in reading order are the ones kept');
  const capped = planImport([file('a.xm', 10), file('b.xm', 10), file('c.xm', 10)], 2);
  assert.deepEqual(capped.accepted.map((c) => c.path), ['a.xm', 'b.xm']);
  assert.equal(capped.overLimit, 1);
  const full = planImport([file('a.xm', 10)], 0);
  assert.deepEqual(full.accepted, []);
  assert.equal(full.overLimit, 1);
});

const candidate = fc.record({
  path: fc.tuple(fc.constantFrom('', 'a/', 'B/', 'a/b/'), fc.oneof(fc.stringMatching(/^[A-Za-z0-9 _-]{1,8}$/), fc.constantFrom('Track', 'track', 'TRACK')), fc.constantFrom('.xm', '.XM', '.s3m', '.S3M', '.mod', '.txt', '')),
  bytes: fc.oneof(fc.integer({ min: 0, max: 4096 }), fc.constant(MODULE_MAX_BYTES + 1)),
}).map(({ path: [folder, stem, extension], bytes }) => file(`${folder}${stem}${extension}`, bytes));

test('every candidate is accounted for once, and the order does not depend on the order found', () => {
  fc.assert(
    fc.property(fc.array(candidate, { maxLength: 60 }), fc.integer(), (candidates, seed) => {
      const plan = planImport(candidates);
      assert.equal(plan.accepted.length + plan.notModules + plan.tooLarge + plan.overLimit, candidates.length);
      for (const kept of plan.accepted) {
        const lower = kept.name.toLowerCase();
        assert.ok(MODULE_EXTENSIONS.some((ext) => lower.endsWith(ext) && lower.length > ext.length) && kept.bytes <= MODULE_MAX_BYTES);
      }
      const reversed = planImport(candidates.toReversed().map((item, index) => (index + seed) % 2 === 0 ? item : { ...item }));
      assert.deepEqual(reversed.accepted.map((item) => item.path), plan.accepted.map((item) => item.path));
    }),
    { seed: 20261113, numRuns: 300 },
  );
});
