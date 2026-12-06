import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  verifyBrowserOfflineRenderAndStereo60Parity,
  verifyMainThreadZeroWasmAndCspCensus,
  verifyPerSongMemoryReclamationAcrossHosts,
  verifyStaleViewGrowthAndLiveSessions,
} from './support/web-wasm-hosts.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('browser WebAssembly adapter guards stale views across real engine memory growth, keeps chunk invariance, and leaks zero sessions', () => {
  const res = verifyStaleViewGrowthAndLiveSessions({ repoRoot: REPO_ROOT });
  assert.equal(res.uncheckedStaleViewFailedAsExpected, true);
  assert.equal(res.checkedViewMatchedAfterGrowth, true);
  assert.equal(res.chunkInvarianceMatched, true);
  assert.equal(res.liveSessionsAfterSuite, 0);
});

test('all three web host adapters reclaim WebAssembly memory after a 20 MB song and across 300 sequential songs', async () => {
  const res = await verifyPerSongMemoryReclamationAcrossHosts({
    repoRoot: REPO_ROOT,
    sequentialSongCount: 300,
  });
  assert.equal(res.inspectorLargeThenSmallWithinOnePage, true);
  assert.equal(res.exportLargeThenSmallWithinOnePage, true);
  assert.equal(res.workletLargeThenSmallWithinOnePage, true);
  assert.equal(res.inspector300SongsWithinOnePage, true);
  assert.equal(res.export300SongsWithinOnePage, true);
  assert.equal(res.worklet300SongsWithinOnePage, true);
  assert.equal(res.liveSessionsAfterAll, 0);
});

test('page main thread never compiles or instantiates WebAssembly, CSP stays unchanged, and broken worklet load shows words', async () => {
  const res = await verifyMainThreadZeroWasmAndCspCensus({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.disallowedWasmCompileSites, []);
  assert.deepEqual(res.mainThreadWasmCallsRecorded, []);
  assert.equal(res.cspPolicyUnchanged, true);
  assert.equal(res.workletBrokenModuleShowsWords, true);
});

test('browser worklet offline render matches Node bit-for-bit across all corpus songs and honors 60% stereo separation and 100% export', async () => {
  const res = await verifyBrowserOfflineRenderAndStereo60Parity({ repoRoot: REPO_ROOT });
  assert.ok(res.corpusTotal >= 196, `expected >= 196 corpus entries, got ${String(res.corpusTotal)}`);
  assert.equal(res.corpusOfflineRendered, res.corpusTotal);
  assert.deepEqual(res.corpusOfflineMismatches, []);
  assert.equal(res.stereo60TwoSongsMatched, true);
  assert.equal(res.stereo60SecondSongFromFrameZero, true);
  assert.equal(res.exportAt60Matches100AndCliByteExact, true);
  assert.equal(res.exportDialogShows100PercentNotice, true);
});

