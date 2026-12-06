import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { workspaceVersion } from '../scripts/version.ts';
import {
  runAudioCallbackZeroAllocAndParity,
  runCorpusWavByteParityCheck,
  runWavQuantizerParityCheck,
  verifyCliCorePurityAndContracts,
  verifyWavCrateIsolation,
} from './support/cli-core-and-wav.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('lighttracker-wav stays no_std, forbids unsafe, and depends on no parser, terminal, or audio crate', () => {
  const res = verifyWavCrateIsolation({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.normalDependencies, ['libm v0.2.16', `lighttracker-wav v${workspaceVersion()}`]);
  assert.equal(res.noStdVerified, true);
  assert.equal(res.forbidUnsafeVerified, true);
  assert.equal(res.wasmNoStdBuildOk, true);
  assert.deepEqual(res.forbiddenDependencyHits, []);
});

test('lighttracker-wav quantizer matches shipped WebAssembly WAV over 1,000,000 random samples, edge cases, and exact halves', () => {
  const res = runWavQuantizerParityCheck({
    repoRoot: REPO_ROOT,
    randomSamples: 1_000_000,
    seed: 0x2f6b9e1d,
  });
  assert.equal(res.randomSamplesChecked, 1_000_000);
  assert.equal(res.randomMismatches, 0);
  assert.ok(res.edgeCasesChecked >= 16, `expected >= 16 edge cases, got ${String(res.edgeCasesChecked)}`);
  assert.equal(res.edgeMismatches, 0);
  assert.ok(res.exactHalfCasesChecked >= 24, `expected >= 24 exact-half cases, got ${String(res.exactHalfCasesChecked)}`);
  assert.ok(res.exactHalfPositiveCount >= 12, `expected >= 12 positive halves, got ${String(res.exactHalfPositiveCount)}`);
  assert.ok(res.exactHalfNegativeCount >= 12, `expected >= 12 negative halves, got ${String(res.exactHalfNegativeCount)}`);
  assert.equal(res.exactHalfMismatches, 0);
  assert.equal(res.negativeZeroAdvancesRngAndReturnsZero, true);
  assert.equal(res.nonFiniteRefused, true);
  assert.equal(res.zeroSeedRefused, true);
});

test('lighttracker-wav renders every corpus entry byte-for-byte identical to the page WAV export', async () => {
  const res = await runCorpusWavByteParityCheck({
    repoRoot: REPO_ROOT,
    sampleRate: 48_000,
  });
  assert.equal(res.corpusCount, 196);
  assert.deepEqual(res.mismatches, []);
  assert.equal(res.headerFirstStreamingMatchesBuffered, true);
});

test('lighttracker-cli-core touches no argument parser, environment, terminal, color, or exit-code API', () => {
  const res = verifyCliCorePurityAndContracts({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.forbiddenDependencyHits, []);
  assert.deepEqual(res.forbiddenSymbolHits, []);
  assert.equal(res.censusCatchesInjectedViolations, true);
  assert.equal(res.descriptorSha256Matches, true);
  assert.equal(res.stereoRangeMatchesEngine, true);
  assert.equal(res.coreTestsPassedWithoutSpawning, true);
});

test('audio callback renders consecutive songs at 44.1 and 96 kHz across formats with zero allocations, zero frees, and no locks', () => {
  const res = runAudioCallbackZeroAllocAndParity({ repoRoot: REPO_ROOT });
  assert.equal(res.allocatedBytes, 0);
  assert.equal(res.deallocatedBytes, 0);
  assert.deepEqual(res.sampleFormatsVerified, ['f32', 'i16', 'u16', 'i32']);
  assert.deepEqual(res.ratesVerifiedHz, [44_100, 96_000]);
  assert.ok(res.consecutiveSongsVerified >= 2, `expected >= 2 consecutive songs, got ${String(res.consecutiveSongsVerified)}`);
  assert.equal(res.frameExactAt44100, true);
  assert.equal(res.frameExactAt96000, true);
  assert.equal(res.stereoSeparation50FromFrameZero, true);
  assert.equal(res.trailingSilenceVerified, true);
  assert.deepEqual(res.lockOrWaitCensusHits, []);
  assert.equal(res.lockCensusCatchesInjectedMutex, true);
});

