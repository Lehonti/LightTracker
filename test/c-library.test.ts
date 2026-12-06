import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  verifyCHarnessGuardsThreadsAndFault,
  verifyHeaderSymbolsAndAbiPin,
  verifyReadmeCommandsAndGateToolCheck,
  verifyStandinAndCppParity,
} from './support/c-library.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('generated C99 header regenerates cleanly, compiles in C99 and C++17, matches shared/static nm symbols, and holds the ABI pin', () => {
  const res = verifyHeaderSymbolsAndAbiPin({ repoRoot: REPO_ROOT });
  assert.equal(res.regenerationDiffBytes, 0);
  assert.equal(res.c99SyntaxOk, true);
  assert.equal(res.cpp17SyntaxOk, true);
  assert.equal(res.doubleIncludeC99Ok, true);
  assert.equal(res.doubleIncludeCpp17Ok, true);
  assert.equal(res.missingCppGuardSyntaxOk, true);
  assert.equal(res.missingCppGuardLinkFailed, true);
  assert.equal(res.declaredFunctionCount, 49);
  assert.equal(res.sharedSymbolCount, 49);
  assert.equal(res.sharedExactMatch, true);
  assert.equal(res.faultSharedExactMatch, true);
  assert.equal(res.staticContainsAllDeclared, true);
  assert.equal(res.committedAbiPinMatches, true);
  assert.equal(res.abiPinDetectsWidenParam, true);
  assert.equal(res.abiPinDetectsRemoveFn, true);
  assert.equal(res.abiPinDetectsCodeChange, true);
  assert.equal(res.abiPinDetectsFormatReorder, true);
  assert.equal(res.abiPinIgnoresCommentReword, true);
  assert.equal(res.abiPinIgnoresDeclSwap, true);
});

test('C99 stand-in matches Rust engine f32 and CLI WAV i16 across all 196 corpus modules for both links and C++17 smoke calls all 49 functions', () => {
  const res = verifyStandinAndCppParity({ repoRoot: REPO_ROOT });
  assert.equal(res.standinIncludesClean, true);
  assert.deepEqual(res.unexpectedStandinIncludes, []);
  assert.equal(res.shippedFlagsHaveLto, true);
  assert.equal(res.shippedFlagsHaveOverflowChecks, true);
  assert.equal(res.shippedFlagsAvoidPanicAbort, true);
  assert.equal(res.formatsOutputMatchesStaticAndShared, true);
  assert.equal(res.probeAndInfoVerified, true);
  assert.equal(res.controlsSeekAndPositionVerified, true);
  assert.equal(res.stereoSeparationMatchesCliWav, true);
  assert.equal(res.corpusCheckedCount, 196);
  assert.equal(res.f32StaticSharedMismatchCount, 0);
  assert.equal(res.f32EngineMismatchCount, 0);
  assert.equal(res.i16StaticSharedMismatchCount, 0);
  assert.equal(res.i16CliWavMismatchCount, 0);
  assert.equal(res.cppSmokeStaticPassed, true);
  assert.equal(res.cppSmokeSharedPassed, true);
  assert.equal(res.cppSmokeCallsAllDeclaredFunctions, true);
});

test('C99 test harness passes guarded-page reads on all 196 corpus files, traps SIGSEGV on overrun, passes concurrent pthreads, and survives caught faults', () => {
  const res = verifyCHarnessGuardsThreadsAndFault({ repoRoot: REPO_ROOT });
  assert.equal(res.guardedStaticPassed, true);
  assert.equal(res.guardedSharedPassed, true);
  assert.equal(res.guardedFilesVerified, 196);
  assert.equal(res.overflowF32Signal, 'SIGSEGV');
  assert.equal(res.overflowI16Signal, 'SIGSEGV');
  assert.equal(res.threadsStaticPassed, true);
  assert.equal(res.threadsSharedPassed, true);
  assert.equal(res.faultHarnessPassed, true);
  assert.equal(res.faultPrintedPanicToStderr, true);
});

test('README C library commands run verbatim including symbol-hidden static plugin linkage and rust-gate refuses missing cbindgen', () => {
  const res = verifyReadmeCommandsAndGateToolCheck({ repoRoot: REPO_ROOT });
  assert.equal(res.callsAndLimitsPrecedingBuild, true);
  assert.ok(res.readmeCommandsExecuted >= 11, `expected >= 11 README commands, got ${String(res.readmeCommandsExecuted)}`);
  assert.deepEqual(res.readmeCommandFailures, []);
  assert.equal(res.readmeRegeneratedHeaderIdentical, true);
  assert.deepEqual(res.excludedLibsPluginExports, ['my_plugin_abi']);
  assert.deepEqual(res.excludedLibsLeakedLtSymbols, []);
  assert.notEqual(res.gateMissingCbindgenExitCode, 0);
  assert.equal(res.gateMissingCbindgenNamedTool, true);
});

