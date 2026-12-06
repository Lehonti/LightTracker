import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { workspaceVersion } from '../scripts/version.ts';
import { assertWasmBuildFresh } from './support/wasm-host.ts';
import {
  verifyShippedWasmDeterminismAcrossHomes,
  verifyShippedWasmIsolationAndInstances,
} from './support/wasm-shipped.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('lighttracker-wasm is the sole wasm-bindgen crate, ships zero imports and zero test exports, and starts independent instances', () => {
  assert.throws(
    () => {
      assertWasmBuildFresh(Number.MAX_SAFE_INTEGER);
    },
    /stale|older|rebuild/i,
  );
  const res = verifyShippedWasmIsolationAndInstances({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.wasmBindgenDependents, ['lighttracker-wasm']);
  assert.deepEqual(res.engineDependencies, ['libm v0.2.16', `lighttracker-engine v${workspaceVersion()}`]);
  assert.deepEqual(res.shippedImports, []);
  assert.equal(res.shippedExportsMatchKeptList, true);
  assert.equal(res.shippedImportsMatchKeptList, true);
  assert.deepEqual(res.leakedTestExports, []);
  assert.equal(res.twoInstancesHaveDistinctMemories, true);
  assert.equal(res.numericSmokeRoundTripOk, true);
  assert.equal(res.liveSessionsAfterClose, 0);
});

test('shipped WebAssembly module builds bit-identically across two separate checkout paths and two separate cargo homes', () => {
  const res = verifyShippedWasmDeterminismAcrossHomes({ repoRoot: REPO_ROOT });
  assert.equal(res.distinctCheckoutPaths, true);
  assert.equal(res.distinctCargoHomes, true);
  assert.equal(res.firstSha256.length, 64);
  assert.equal(res.firstSha256, res.secondSha256);
  assert.ok(res.wasmByteLength > 0, `expected non-empty shipped wasm, got ${String(res.wasmByteLength)}`);
});

