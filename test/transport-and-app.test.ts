import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { workspaceVersion } from '../scripts/version.ts';
import {
  runTransportAudioAndStereoProofs,
  runWorkletProtocolParityCheck,
  verifyTransportAndAppIsolationAndSharing,
} from './support/transport-and-app.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('lighttracker-transport and lighttracker-app hold no toolkit crates, no shared cells in app, and one audio definition', () => {
  const res = verifyTransportAndAppIsolationAndSharing({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.transportToolkitHits, []);
  assert.deepEqual(res.appToolkitHits, []);
  assert.deepEqual(res.appSharedCellHits, []);
  assert.deepEqual(res.engineDependencies, ['libm v0.2.16', `lighttracker-engine v${workspaceVersion()}`]);
  assert.deepEqual(res.duplicateAudioDefinitionHits, []);
  assert.deepEqual(res.disallowedOsCfgHits, []);
  assert.equal(res.windowsCheckEngineOk, true);
  assert.equal(res.windowsCheckTransportOk, true);
  assert.equal(res.windowsCheckAppOk, true);
});

test('native transport matches the page worklet processor report-for-report on scripted, seeded-walk, and delayed-load runs', async () => {
  const res = await runWorkletProtocolParityCheck({
    repoRoot: REPO_ROOT,
    seededWalkCount: 30,
  });
  assert.ok(res.corpusEntriesTested >= 3, `expected >= 3 corpus entries, got ${String(res.corpusEntriesTested)}`);
  assert.equal(res.scriptedReportsMatched, true);
  assert.equal(res.delayedLoadReportsMatched, true);
  assert.equal(res.delayedLoadLeadingQuantaExactZero, true);
  assert.equal(res.seededWalksChecked, 30);
  assert.equal(res.seededWalkMismatches, 0);
  assert.equal(res.staleProcessorSourceRefused, true);
  assert.equal(res.staleImportedFileRefused, true);
  assert.equal(res.withheldReportDetected, true);
});

test('transport audio callback loads ten songs while playing with zero allocations, zero frees, rate recovery, stereo and interpolation parity, and later songs', () => {
  const res = runTransportAudioAndStereoProofs({ repoRoot: REPO_ROOT });
  assert.equal(res.songsLoadedWhilePlaying, 10);
  assert.equal(res.allocatedBytes, 0);
  assert.equal(res.deallocatedBytes, 0);
  assert.deepEqual(res.lockOrWaitCensusHits, []);
  assert.equal(res.rateRecoveryWithinOneTick, true);
  assert.equal(res.stereoAt60FromFrameZero, true);
  assert.equal(res.stereoChangedMidSongExact, true);
  assert.equal(res.stereoPersistedToSecondSongExact, true);
  assert.equal(res.stereoPreservedAcrossRateChange, true);
  assert.equal(res.interpolationFromFrameZeroExact, true);
  assert.equal(res.interpolationChangedMidSongExact, true);
  assert.equal(res.interpolationPersistedToSecondSongExact, true);
  assert.equal(res.modFilterFromFrameZeroExact, true);
  assert.equal(res.modFilterChangedMidSongExact, true);
  assert.equal(res.modFilterPersistedToSecondSongExact, true);
  assert.equal(res.laterSongLoadedExact, true);
  assert.equal(res.missingSongPlaysFirst, true);
  assert.equal(res.playAsOpenmptExact, true);
});

