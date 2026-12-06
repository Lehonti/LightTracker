import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { evenly } from '../../../../test/support/fixtures.ts';
import type { ChannelView, EngineView } from '../engine/protocol.ts';
import { settleGlow } from './glow.ts';

const SEED = 20261114;
// Float32Array precision (~7 digits).
const CLOSE = 1e-6;
const EXPECTED_ATTACK_MS = 12;
const EXPECTED_RELEASE_MS = 150;
const EXPECTED_LONGEST_STEP_MS = 250;

function voice(active: boolean, level: number): ChannelView {
  return { active, instrument: 1, sampleIndex: 0, position: 0, step: 1, level, pan: 128, note: 49, triggeredAt: 0 };
}

function viewOf(channels: readonly ChannelView[]): EngineView {
  return { order: 0, pattern: 0, row: 0, rows: 64, tick: 0, speed: 6, tempo: 125, globalVolume: 64, frames: 0, seconds: 0, ended: false, loopCount: 0, channels };
}

function close(actual: number | undefined, expected: number, what: string): void {
  assert.ok(actual !== undefined && Math.abs(actual - expected) < CLOSE, `${what}: ${actual}, expected ${expected}`);
}

test('a struck voice lights within a time constant of 12 ms, and a stopped one lets go over 150 ms', () => {
  const glow = new Float32Array(1);
  const sounding = viewOf([voice(true, 1)]);
  settleGlow(glow, sounding, [], true, EXPECTED_ATTACK_MS);
  close(glow[0], 1 - Math.exp(-1), 'one attack constant');
  settleGlow(glow, sounding, [], true, 4 * EXPECTED_ATTACK_MS);
  close(glow[0], 1 - Math.exp(-5), 'five attack constants');
  glow[0] = 1;
  settleGlow(glow, viewOf([voice(false, 1)]), [], true, EXPECTED_RELEASE_MS);
  close(glow[0], Math.exp(-1), 'one release constant');
  glow[0] = 1;
  settleGlow(glow, viewOf([voice(true, 0)]), [], true, 1000 / 60);
  close(glow[0], Math.exp(-1000 / 60 / EXPECTED_RELEASE_MS), 'one frame of release');
});

test('nothing glows that is not sounding: a paused song, a muted channel, an idle voice all go dark', () => {
  const glow = new Float32Array([1, 1, 1, 1]);
  const view = viewOf([voice(true, 0.8), voice(true, 0.8), voice(false, 0.8), voice(true, 0.8)]);
  settleGlow(glow, view, [], false, EXPECTED_RELEASE_MS);
  for (let channel = 0; channel < 4; channel++) close(glow[channel], Math.exp(-1), `paused channel ${channel}`);
  glow.fill(0);
  settleGlow(glow, view, [1], true, EXPECTED_LONGEST_STEP_MS);
  close(glow[0], 0.8 * (1 - Math.exp(-EXPECTED_LONGEST_STEP_MS / EXPECTED_ATTACK_MS)), 'a sounding channel');
  assert.equal(glow[1], 0, 'a muted channel');
  assert.equal(glow[2], 0, 'an idle voice');
  const wider = new Float32Array(2);
  settleGlow(wider, viewOf([voice(true, 3)]), [], true, EXPECTED_LONGEST_STEP_MS);
  close(wider[0], 1 - Math.exp(-EXPECTED_LONGEST_STEP_MS / EXPECTED_ATTACK_MS), 'a level of 3');
  assert.equal(wider[1], 0);
});

test('a step outside 0..250 ms counts as its nearest bound: a tab shown again does not jump, nor run backward', () => {
  const glow = new Float32Array([1]);
  settleGlow(glow, viewOf([voice(false, 0)]), [], true, 3_600_000);
  close(glow[0], Math.exp(-EXPECTED_LONGEST_STEP_MS / EXPECTED_RELEASE_MS), 'an hour away');
  const before = glow[0];
  settleGlow(glow, viewOf([voice(true, 1)]), [], true, -40);
  assert.equal(glow[0], before, 'a step back in time');
});

test(`two steps make the glow one step of their sum makes, rising or falling (seed ${SEED})`, () => {
  const seen = { rising: 0, falling: 0 };
  const cases = fc.record(
    { from: evenly(0, 1), level: evenly(0, 1), first: evenly(0, 120), second: evenly(0, 120) },
    { noNullPrototype: true },
  );
  fc.assert(
    fc.property(cases, ({ from, level, first, second }) => {
      const view = viewOf([voice(true, level)]);
      const twice = new Float32Array([from]);
      settleGlow(twice, view, [], true, first);
      settleGlow(twice, view, [], true, second);
      const once = new Float32Array([from]);
      settleGlow(once, view, [], true, first + second);
      // Float32Array rounds after each step.
      assert.ok(Math.abs((twice[0] ?? 0) - (once[0] ?? 0)) < 4e-7, `${twice[0]} after two steps, ${once[0]} after one`);
      if (level > Math.fround(from)) seen.rising++;
      else seen.falling++;
    }),
    { seed: SEED, numRuns: 2000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 500, `only ${count} cases: ${kind}`);
});

test('a voice struck every row never flickers: between hits the glow keeps most of its light', () => {
  const glow = new Float32Array(1);
  const frame = 1000 / 60;
  let lowest = Infinity;
  let highest = 0;
  for (let index = 0; index < 600; index++) {
    const sounding = (index * frame) % 120 < 60;
    settleGlow(glow, viewOf([voice(sounding, 0.8)]), [], true, frame);
    if (index < 60) continue;
    lowest = Math.min(lowest, glow[0] ?? 0);
    highest = Math.max(highest, glow[0] ?? 0);
  }
  assert.ok(highest > 0.79, `the glow reaches the level: ${highest}`);
  assert.ok(lowest >= highest * Math.exp(-(60 + frame) / EXPECTED_RELEASE_MS) - CLOSE, `lowest ${lowest} of ${highest}`);
});
