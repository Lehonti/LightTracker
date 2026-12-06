import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  MOD_FILTER_HINT,
  MOD_FILTER_WORDS,
  INTERPOLATION_WORDS,
  PLAY_AS_HINT,
  PLAY_AS_WORDS,
} from '../web/src/lib/app/words.ts';
import {
  runGtkWindowWalkVirtualizationAndDelays,
  verifyGtkCrateCensusesAndLinkage,
} from './support/gtk-player.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('lighttracker-gtk keeps GTK 4.10 floor, single-owner adapters, zero format tables, and documented runtime linkage', () => {
  const res = verifyGtkCrateCensusesAndLinkage({ repoRoot: REPO_ROOT });
  assert.deepEqual(res.gtkFeatureFlags, ['v4_10']);
  assert.deepEqual(res.sendSyncWrapperHits, []);
  assert.deepEqual(res.appSharedCellHits, []);
  assert.deepEqual(res.gtkUnaccountedSharedCellHits, []);
  assert.ok(
    res.gtkSharedCellHitsCount <= 5,
    `expected at most 5 accounted OS-adapter boundary cells in lighttracker-gtk, got ${String(res.gtkSharedCellHitsCount)}`,
  );
  assert.deepEqual(res.disallowedOsCfgHits, []);
  assert.deepEqual(res.gtkFormatTableHits, []);
  assert.deepEqual(res.duplicateAudioOrWavDefinitionHits, []);
  assert.deepEqual(res.lddLibadwaitaHits, []);
  assert.equal(res.readmeCoversRuntimeLibraryFamilies, true);
  assert.equal(res.denyTomlAllowListExact, true);
});

test('GTK window walks every state via actions, virtualizes large lists, stays responsive under 500 ms delays, and captures screens', () => {
  const res = runGtkWindowWalkVirtualizationAndDelays({
    repoRoot: REPO_ROOT,
    screenshotDir: join(REPO_ROOT, 'target/gtk-screenshots'),
  });
  assert.deepEqual(res.stackScreensVisited, ['empty', 'loading', 'ready', 'failed']);
  assert.equal(res.allGesturesActionBacked, true);
  assert.ok(
    res.playlist10kBoundRows > 0 && res.playlist10kBoundRows <= 64,
    `expected 1..=64 bound playlist rows out of 10,000, got ${String(res.playlist10kBoundRows)}`,
  );
  assert.ok(
    res.pattern256BoundRows > 0 && res.pattern256BoundRows <= 64,
    `expected 1..=64 bound pattern rows out of 256, got ${String(res.pattern256BoundRows)}`,
  );
  assert.equal(res.patternCursorMoveRebinds, 0);
  assert.equal(res.patternWordsMatchEngine, true);
  assert.ok(res.delay500msParseTicks >= 10, `parse delay ticks: ${String(res.delay500msParseTicks)}`);
  assert.equal(res.delay500msParseActionHandled, true);
  assert.ok(res.delay500msMeasureTicks >= 10, `measure delay ticks: ${String(res.delay500msMeasureTicks)}`);
  assert.equal(res.delay500msMeasureActionHandled, true);
  assert.ok(res.delay500msBuildTicks >= 10, `build delay ticks: ${String(res.delay500msBuildTicks)}`);
  assert.equal(res.delay500msBuildActionHandled, true);
  assert.deepEqual(res.unexpectedRuntimeThreads, []);
  assert.equal(res.screenshotsCaptured, 10);
  assert.equal(res.allScreenshotsNonBlankPng, true);
});

test('the GTK player names each interpolation and its sound as the web page does', () => {
  const source = readFileSync(join(REPO_ROOT, 'crates/lighttracker-gtk/src/interpolation_view.rs'), 'utf8');
  const arms = [...source.matchAll(/InterpolationMode::(\w+)\s*=>\s*\(\s*"([^"]*)"\s*,\s*"([^"]*)"\s*,?\s*\)/g)].map(
    ([, variant = '', name, sound]) => [variant.toLowerCase(), { name, sound }] as const,
  );
  assert.deepEqual(Object.fromEntries(arms), INTERPOLATION_WORDS);
});

test('the GTK player names each MOD filter and its hint as the web page does', () => {
  const source = readFileSync(join(REPO_ROOT, 'crates/lighttracker-gtk/src/mod_filter_view.rs'), 'utf8');
  const arms = [...source.matchAll(/ModFilter::(\w+)\s*=>\s*"([^"]*)"/g)].map(
    ([, variant = '', name]) => [variant.toLowerCase(), name] as const,
  );
  assert.deepEqual(Object.fromEntries(arms), MOD_FILTER_WORDS);
  const hint = /const\s+MOD_FILTER_HINT\s*:\s*&str\s*=\s*"([^"]*)"/.exec(source)?.[1];
  assert.equal(hint, MOD_FILTER_HINT, 'hint matches web page');
});

test('the GTK player names each Play as mode and its hint as the web page does', () => {
  const source = readFileSync(join(REPO_ROOT, 'crates/lighttracker-gtk/src/play_as_view.rs'), 'utf8');
  const arms = [...source.matchAll(/PlayAs::(\w+)\s*=>\s*"([^"]*)"/g)].map(
    ([, variant = '', name]) => [variant.toLowerCase(), name] as const,
  );
  assert.deepEqual(Object.fromEntries(arms), PLAY_AS_WORDS);
  const hint = /const\s+PLAY_AS_HINT\s*:\s*&str\s*=\s*"([^"]*)"/.exec(source)?.[1];
  assert.equal(hint, PLAY_AS_HINT, 'hint matches web page');
});

