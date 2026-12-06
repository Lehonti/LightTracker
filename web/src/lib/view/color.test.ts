import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { cssColor, parseColor, type Color } from './color.ts';

const SEED = 20261114;

function parsed(text: string): Color {
  const outcome = parseColor(text);
  if (!outcome.ok) throw new Error(`${text}: ${outcome.error.kind}`);
  return outcome.value;
}

function refusal(text: string) {
  const outcome = parseColor(text);
  if (outcome.ok) throw new Error(`${text} was read as ${JSON.stringify(outcome.value)}`);
  return outcome.error.kind;
}

test('the tokens of both schemes read as their digits say (derived by hand)', () => {
  assert.deepStrictEqual(parsed('#0a1118'), { red: 0x0a, green: 0x11, blue: 0x18, alpha: 1 });
  assert.deepStrictEqual(parsed('#ffb347'), { red: 255, green: 179, blue: 71, alpha: 1 });
  assert.deepStrictEqual(parsed('#A8300A'), { red: 168, green: 48, blue: 10, alpha: 1 });
  assert.deepStrictEqual(parsed('rgb(255 179 71 / 0.13)'), { red: 255, green: 179, blue: 71, alpha: 0.13 });
  assert.deepStrictEqual(parsed('rgb(168 48 10 / 0.1)'), { red: 168, green: 48, blue: 10, alpha: 0.1 });
  assert.deepStrictEqual(parsed('  rgba(255, 179, 71, 0.13) '), { red: 255, green: 179, blue: 71, alpha: 0.13 });
  assert.deepStrictEqual(parsed('rgb(1,2,3)'), { red: 1, green: 2, blue: 3, alpha: 1 });
  assert.deepStrictEqual(parsed('rgba(0 0 0 / 50%)'), { red: 0, green: 0, blue: 0, alpha: 0.5 });
  assert.deepStrictEqual(parsed('#f80'), { red: 0xff, green: 0x88, blue: 0x00, alpha: 1 });
  assert.deepStrictEqual(parsed('#f808'), { red: 0xff, green: 0x88, blue: 0x00, alpha: 0x88 / 255 });
  assert.deepStrictEqual(parsed('#00000080'), { red: 0, green: 0, blue: 0, alpha: 128 / 255 });
});

test('forms it does not read, and channels out of range, are refused by kind', () => {
  for (const text of ['', 'amber', 'transparent', 'hsl(30 100% 64%)', 'color-mix(in srgb, red, blue)', '#ffb34', '#ffb3477', 'rgb(1 2)', 'rgb(1, 2 3)', 'rgb(1 2 3 4)', 'rgb(1 2 3, 0.5)', 'rgb(a b c)', 'var(--now)']) {
    assert.equal(refusal(text), 'unknownForm', text);
  }
  for (const text of ['rgb(256 0 0)', 'rgb(-1 0 0)', 'rgb(0 0 0 / 1.5)', 'rgba(0, 0, 0, -0.1)', 'rgb(0 0 0 / 101%)']) {
    assert.equal(refusal(text), 'outOfRange', text);
  }
});

test(`the canvas's text of a color reads back as the color, at any opacity (seed ${SEED})`, () => {
  const seen = { opaque: 0, translucent: 0, faded: 0 };
  const colors = fc.record(
    {
      red: fc.integer({ min: 0, max: 255 }),
      green: fc.integer({ min: 0, max: 255 }),
      blue: fc.integer({ min: 0, max: 255 }),
      alpha: fc.oneof(fc.constant(1), fc.double({ min: 0, max: 1, noNaN: true })),
    },
    { noNullPrototype: true },
  );
  fc.assert(
    fc.property(colors, fc.oneof(fc.constant(1), fc.constant(0), fc.double({ min: 0, max: 1, noNaN: true })), (color, opacity) => {
      assert.deepStrictEqual(parsed(cssColor(color, opacity)), { ...color, alpha: color.alpha * opacity });
      if (color.alpha === 1 && opacity === 1) seen.opaque++;
      else if (opacity === 1) seen.translucent++;
      else seen.faded++;
    }),
    { seed: SEED, numRuns: 2000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 100, `only ${count} colors: ${kind}`);
});
