import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  runCliDeterminismAndStereoChecks,
  runCliHandoverItemsAndOracleCheck,
  runCliKillInterruptAndOccupiedPathChecks,
  runCliSignalsPipesPanicAndPlayChecks,
  runCliStrangerScriptAndReadmeCheck,
  verifyCliDependencyAndWritePathCensuses,
} from './support/cli-tool.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('lighttracker depends on no HTTP, TLS, or socket crates and opens only outputs or sibling temp files for writing', () => {
  const res = verifyCliDependencyAndWritePathCensuses({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.forbiddenNetworkDependencyHits, []);
  assert.deepEqual(res.unexpectedWriteOpenHits, []);
  assert.equal(res.shippedBinaryHasNoTestHooks, true);
  assert.equal(res.homeDirectoryUnchangedAfterRun, true);
});

test('lighttracker satisfies hand-over items 1-13, random argv totality, diagnostic catalog coverage, and describe-driven exit oracle', () => {
  const res = runCliHandoverItemsAndOracleCheck({
    repoRoot: REPO_ROOT,
    randomArgvCases: 250,
  });
  assert.equal(res.jsonOutputValidAndPipeClean, true);
  assert.equal(res.terminalEscapesControlChars, true);
  assert.equal(res.closedStdinNeverHangs, true);
  assert.equal(res.didYouMeanAndReflexesVerified, true);
  assert.equal(res.randomArgvChecked, 250);
  assert.equal(res.randomArgvPanics, 0);
  assert.equal(res.dryRunWorksOnEveryVerb, true);
  assert.equal(res.allRegisteredDiagnosticsExercised, true);
  assert.deepEqual(res.unregisteredDiagnosticHits, []);
  assert.equal(res.describeOraclePredictionsMatched, res.describeOracleCases);
  assert.ok(res.describeOracleCases >= 20, `expected >= 20 oracle cases, got ${String(res.describeOracleCases)}`);
  assert.equal(res.unmappedCodesNeverReturned, true);
  assert.equal(res.noConfigAndNoByVerified, true);
  assert.equal(res.stdinToStdoutFilterWorks, true);
  assert.equal(res.jsonlFramingVerified, true);
});

test('lighttracker handles closed stdout, SIGINT, SIGTERM on ten-minute XM, deliberate panic, and soundless audio exit cleanly', () => {
  const res = runCliSignalsPipesPanicAndPlayChecks({ repoRoot: REPO_ROOT });
  assert.equal(res.closedPipeExitCode, 141);
  assert.equal(res.closedPipeStderrBytes, 0);
  assert.equal(res.sigintExitCode, 130);
  assert.equal(res.sigintLeftoverTempFiles, 0);
  assert.equal(res.sigtermExitCode, 143);
  assert.equal(res.sigtermLeftoverTempFiles, 0);
  assert.equal(res.panicExitCode, 70);
  assert.equal(res.panicDiagnosticHasLocation, true);
  assert.equal(res.soundlessPlayExitCode, 69);
  assert.equal(res.soundlessPlayNamedMissingOutput, true);
  assert.equal(res.cpalCallbackDelegatesOnlyToCore, true);
});

test('lighttracker writes whole files across SIGKILL points, refuses link aliasing, enforces occupied-path rules, and isolates concurrent runs', () => {
  const res = runCliKillInterruptAndOccupiedPathChecks({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.sigkillPointsVerified, ['after-first-write', 'mid-write', 'before-rename']);
  assert.equal(res.sigkillCorruptedDestinations, 0);
  assert.equal(res.hardLinkOutputRefusedAsUsage, true);
  assert.equal(res.symLinkOutputRefusedAsUsage, true);
  assert.equal(res.symLinkDestinationNotWrittenThrough, true);
  assert.equal(res.occupiedPathMatrixCasesPassed, res.occupiedPathMatrixTotal);
  assert.ok(res.occupiedPathMatrixTotal >= 8, `expected >= 8 occupied-path cases, got ${String(res.occupiedPathMatrixTotal)}`);
  assert.equal(res.intoNamingRulesAndCollisionVerified, true);
  assert.equal(res.multiInputOutputSuggestsInto, true);
  assert.equal(res.concurrentIntoRunsWhole, true);
});

test('lighttracker render and info are deterministic across environment changes and honor stereo separation across files and invalid bounds', async () => {
  const res = await runCliDeterminismAndStereoChecks({ repoRoot: REPO_ROOT });
  assert.equal(res.renderDeterministicAcrossEnv, true);
  assert.equal(res.infoJsonDeterministicAcrossEnv, true);
  assert.equal(res.cliRenderMatchesPageWavBytes, true);
  assert.deepEqual(res.stereoLevelsVerified, [0, 50, 62.5, 200]);
  assert.equal(res.stereoLevelsByteExact, true);
  assert.equal(res.multiFileStereoVerified, true);
  assert.deepEqual(res.invalidStereoValuesRefused, ['201', '-1', 'wide', 'nan', 'inf']);
  assert.equal(res.invalidStereoWroteNoFiles, true);
});

test('stranger script converts a folder without loops or parsing and every README command executes cleanly', () => {
  const res = runCliStrangerScriptAndReadmeCheck({ repoRoot: REPO_ROOT });
  assert.equal(res.strangerScriptGoldenOk, true);
  assert.equal(res.strangerScriptStopsOnUnreadable, true);
  assert.ok(res.readmeCommandsExecuted >= 4, `expected >= 4 README commands, got ${String(res.readmeCommandsExecuted)}`);
  assert.deepEqual(res.readmeCommandFailures, []);
});

