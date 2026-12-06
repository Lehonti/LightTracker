import assert from 'node:assert/strict';
import { test } from 'node:test';
import { storage } from '../../../test/support/storage.ts';
import type { Zoom } from '../lib/view/lanes.ts';
import { zoomStore } from './zoom-store.ts';

const ZOOMS = ['auto', 'full', 'noteInstrument', 'note'] as const satisfies readonly Zoom[];

const KEY = 'LightTracker /LightTracker/ lane detail';

test('each zoom kept loads back as itself, under its own key; with none kept it loads as undefined', () => {
  const held = storage(undefined);
  const store = zoomStore(() => held, KEY);
  assert.deepEqual(store.load(), { ok: true, value: undefined });
  for (const zoom of ZOOMS) {
    assert.deepEqual(store.save(zoom), { ok: true, value: undefined });
    assert.deepEqual(store.load(), { ok: true, value: zoom });
  }
  assert.deepEqual(zoomStore(() => held, 'another site').load(), { ok: true, value: undefined }, 'another key is another zoom');
});

test('a kept word that names no zoom of this build is refused with the word, never read as one', () => {
  const held = storage(undefined);
  for (const word of ['', 'AUTO', 'notes', '{"zoom":"full"}']) {
    held.setItem(KEY, word);
    assert.deepEqual(zoomStore(() => held, KEY).load(), { ok: false, error: { kind: 'unknownZoom', word } }, JSON.stringify(word));
  }
});

test('a full quota is "full"; storage the browser withholds is "unavailable", as values, never thrown', () => {
  assert.deepEqual(zoomStore(() => storage('QuotaExceededError'), KEY).save('note'), { ok: false, error: { kind: 'full' } });
  const withheld = zoomStore(() => { throw new DOMException('blocked', 'SecurityError'); }, KEY);
  assert.deepEqual(withheld.load(), { ok: false, error: { kind: 'unavailable', reason: 'SecurityError' } });
  assert.deepEqual(withheld.save('full'), { ok: false, error: { kind: 'unavailable', reason: 'SecurityError' } });
});

test('a bug in the storage is not mistaken for a refusal', () => {
  const broken = zoomStore(() => { throw new TypeError('a bug'); }, KEY);
  assert.throws(() => broken.load(), TypeError);
  assert.throws(() => broken.save('auto'), TypeError);
});
