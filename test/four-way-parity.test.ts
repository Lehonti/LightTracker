import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  verifyFourWayModFilterAndPlayAs,
  verifyFourWayCorpusParityAt100,
  verifyFourWayStereo60AndNegativeControl,
} from './support/four-way-parity.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('web page export, CLI render, GTK desktop player port and export, and C stand-in match byte-for-byte and report equal facts across all 196 corpus entries', async (t) => {
  const res = await verifyFourWayCorpusParityAt100({ repoRoot: REPO_ROOT });
  t.diagnostic(
    `corpus=${String(res.checkedCount)}/${String(res.corpusTotal)} warned=${String(res.warnedEntriesCount)} totalWavBytes=${String(res.totalBytesCompared)}`,
  );
  assert.ok(res.corpusTotal >= 196, `expected >= 196 corpus entries, got ${String(res.corpusTotal)}`);
  assert.equal(res.checkedCount, res.corpusTotal);
  assert.ok(res.warnedEntriesCount > 0, 'premise: corpus contains modules with parse warnings');
  assert.ok(res.totalBytesCompared > 0, 'premise: non-empty WAV payloads compared');
  assert.deepEqual(res.wavMismatches, []);
  assert.deepEqual(res.pcmMismatches, []);
  assert.deepEqual(res.factMismatches, []);
  assert.deepEqual(res.trailingSilenceViolations, []);
});

test('stereo separation 60% matches across CLI, desktop player port, C stand-in, and browser worklet while exports stay at 100% and leaving any one at 100% fails', async (t) => {
  const res = await verifyFourWayStereo60AndNegativeControl({ repoRoot: REPO_ROOT });
  t.diagnostic(`stereo60Entries=${res.entries.map((e) => e.id).join(', ')}`);
  assert.equal(res.entriesChecked, 2);
  for (const entry of res.entries) {
    assert.deepEqual(entry.mismatches, [], `${entry.id}: mismatches`);
    assert.equal(entry.threeWayAt60Matched, true, `${entry.id}: three-way 60% match`);
    assert.equal(entry.cliLeftAt100Failed, true, `${entry.id}: negative control CLI left at 100% must fail`);
    assert.equal(entry.playerPortLeftAt100Failed, true, `${entry.id}: negative control player port left at 100% must fail`);
    assert.equal(entry.standinLeftAt100Failed, true, `${entry.id}: negative control C stand-in left at 100% must fail`);
    assert.equal(entry.webWorkletAt60MatchedEngine, true, `${entry.id}: browser worklet 60% frames match engine`);
    assert.equal(entry.webWorkletAt60MatchedThreeWayWav, true, `${entry.id}: browser worklet 60% quantized WAV matches CLI 60%`);
    assert.equal(entry.webUiExportAt60StayedAt100, true, `${entry.id}: web UI export at 60% stays at 100%`);
    assert.equal(entry.playerExportAt60StayedAt100, true, `${entry.id}: player export at 60% stays at 100%`);
  }
  assert.equal(res.allPassed, true);
});

test('Amiga output (A500, A1200) and Play as (OpenMPT) match byte-for-byte across web export, CLI render, GTK player port and export, and C stand-in', async () => {
  const res = await verifyFourWayModFilterAndPlayAs({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.mismatches, []);
  assert.equal(res.a500MatchedFourWay, true);
  assert.equal(res.a1200MatchedFourWay, true);
  assert.equal(res.modFilterModesDistinctFromOffAndEachOther, true);
  assert.equal(res.openmptMatchedFourWay, true);
  assert.equal(res.openmptDistinctFromTracker, true);
});

