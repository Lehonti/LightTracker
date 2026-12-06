import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  verifyDeployConfigAndCrateLicenses,
  verifyOfflineWasmPrecacheAndTruncatedFailure,
  verifyWorkletTrapRecoveryInBrowser,
} from './support/web-wasm-offline-deploy.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('built site precaches shipped WebAssembly for offline play and displays clear failure words on truncated module load', async () => {
  const res = await verifyOfflineWasmPrecacheAndTruncatedFailure({ repoRoot: REPO_ROOT });
  assert.equal(res.swPrecachesEngineWasm, true);
  assert.equal(res.wasmServedAsApplicationWasm, true);
  assert.equal(res.offlineSongPlaysOnRustWasm, true);
  assert.equal(res.truncatedWasmShowsEngineFailureWords, true);
  assert.equal(res.truncatedWasmNotMisreportedAsCorruptFile, true);
});

test('mid-song WebAssembly trap in the audio worklet shows recovery words and allows the next song to play cleanly', async () => {
  const res = await verifyWorkletTrapRecoveryInBrowser({ repoRoot: REPO_ROOT });
  assert.equal(res.shippedWasmUnchangedWithoutTrapFeature, true);
  assert.equal(res.trapOccurredMidSongInBrowser, true);
  assert.equal(res.pageShowedTrapRecoveryWords, true);
  assert.equal(res.nextSongPlayedCleanlyAfterTrap, true);
});

test('public/licenses.txt covers every normal crate in lighttracker-wasm and deploy configs pin the Rust and wasm toolchain', () => {
  const res = verifyDeployConfigAndCrateLicenses({ repoRoot: REPO_ROOT });
  assert.equal(res.releaseProfileMatchesLocks, true);
  assert.ok(res.shippedWasmCrateCount >= 3, `expected >= 3 crates in shipped wasm tree, got ${String(res.shippedWasmCrateCount)}`);
  assert.deepEqual(res.missingLicenseCrates, []);
  assert.equal(res.dockerfilePinsRustAndWasmTools, true);
  assert.equal(res.dockerignoreIncludesWasmBuildInputs, true);
  assert.equal(res.pagesWorkflowPinsRustAndWasmTools, true);
});

