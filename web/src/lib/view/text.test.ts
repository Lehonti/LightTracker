import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { evenly } from '../../../../test/support/fixtures.ts';
import { clock, hex2 } from './text.ts';

const SEED = 20261113;
const BYTES = Array.from({ length: 256 }, (_, byte) => byte);

test('hex2 formats every byte as two uppercase hex digits, and larger integers without truncating', () => {
  for (const byte of BYTES) {
    assert.equal(hex2(byte), byte.toString(16).toUpperCase().padStart(2, '0'), `hex2(${byte})`);
  }
  assert.equal(hex2(10), '0A');
  assert.equal(hex2(256), '100');
});

test('clock formats mm:ss over seeded random seconds, clamping negatives to 00:00 without wrapping past 59 minutes', () => {
  const seen = { negative: 0, fraction: 0, overAnHour: 0 };
  const seconds = fc.oneof(
    evenly(-7200, 7200),
    evenly(3000, 400_000),
    fc.integer({ min: -100, max: 400_000 }),
    fc.double({ min: -1e7, max: 1e7, noNaN: true, noDefaultInfinity: true }),
  );
  fc.assert(
    fc.property(seconds, (value) => {
      if (value < 0) seen.negative++;
      if (!Number.isInteger(value) && Number.isFinite(value)) seen.fraction++;
      if (value > 3600) seen.overAnHour++;
      const whole = Math.max(0, Math.floor(value));
      const want = `${String(Math.floor(whole / 60)).padStart(2, '0')}:${String(whole % 60).padStart(2, '0')}`;
      assert.equal(clock(value), want, `clock(${value})`);
    }),
    { seed: SEED, numRuns: 2000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 100, `only ${count} ${kind} seconds`);
  assert.equal(clock(3725.9), '62:05');
  assert.equal(clock(-0.5), '00:00');
});
