import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { CORPUS } from './support/corpus.ts';
import {
  runCrossTargetBitIdentityCheck,
  verifyShippedCrateSurface,
} from './support/targets-and-surface.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('native x86_64 and wasm32 builds in debug and release render identical bits across all 196 corpus entries and >= 500 walks', () => {
  const res = runCrossTargetBitIdentityCheck({
    repoRoot: REPO_ROOT,
    minWalks: 500,
  });
  assert.deepEqual(res.builds, ['x86_64-debug', 'x86_64-release', 'wasm32-debug', 'wasm32-release']);
  assert.equal(res.corpusCount, CORPUS.length);
  assert.ok(res.walkCount >= 500, `expected >= 500 replayed walks, got ${res.walkCount}`);
  assert.equal(res.canonicalLines.length, res.corpusCount + res.walkCount);
  assert.ok(new Set(res.canonicalLines).size >= CORPUS.length, 'premise: distinct digests across corpus entries');
  assert.deepEqual(
    res.mismatches,
    [],
    `cross-target bit-identity mismatches:\n${res.mismatches.slice(0, 10).join('\n')}`,
  );
});

test('shipped crates enable no test features and export only the locked WASM surface', async () => {
  const res = await verifyShippedCrateSurface({ repoRoot: REPO_ROOT });
  assert.equal(res.engineFeaturesInShippedWasm, '');
  assert.deepEqual(res.shippedWasmExports, res.keptShippedExports);
});
