import assert from 'node:assert/strict';
import { test } from 'node:test';
import { entryId } from '../lib/playlist/playlist.ts';
import type { StoredSession } from '../lib/persist/session.ts';
import { storage } from '../../../test/support/storage.ts';
import { sessionStore } from './session-store.ts';

const KEY = 'LightTracker /LightTracker/ session';

const SESSION: StoredSession = {
  entries: [{ id: entryId(1), name: 'a.xm', path: 'x/a.xm', bytes: 10 }, { id: entryId(2), name: 'b.xm', path: 'b.xm', bytes: 20 }],
  current: entryId(2),
  repeat: 'all',
  shuffle: [entryId(2), entryId(1)],
  position: 12.5,
  volume: 0.8,
  stereoSeparation: 60,
  interpolation: 'none',
  modFilter: 'a1200',
  playAs: 'openmpt',
  subsong: 1,
};

test('a saved session loads back the same, under its own key; with none kept it loads as undefined', () => {
  const held = storage(undefined);
  const store = sessionStore(() => held, KEY);
  assert.deepEqual(store.load(), { ok: true, value: undefined });
  assert.deepEqual(store.save(SESSION), { ok: true, value: undefined });
  assert.deepEqual(store.load(), { ok: true, value: SESSION });
  assert.deepEqual(sessionStore(() => held, 'another site').load(), { ok: true, value: undefined }, 'another key is another session');
});

test('what is not this version of a session is refused as unreadable, never read as a default', () => {
  const held = storage(undefined);
  const store = sessionStore(() => held, KEY);
  held.setItem(KEY, '{not json');
  assert.deepEqual(store.load(), { ok: false, error: { kind: 'unreadable', problem: { kind: 'notASession' } } });
  held.setItem(KEY, JSON.stringify({ version: 2 }));
  assert.deepEqual(store.load(), { ok: false, error: { kind: 'unreadable', problem: { kind: 'otherVersion', version: 2 } } });
});

test('a full quota is "full"; storage the browser withholds is "unavailable", as values, never thrown', () => {
  assert.deepEqual(sessionStore(() => storage('QuotaExceededError'), KEY).save(SESSION), { ok: false, error: { kind: 'full' } });
  const withheld = sessionStore(() => { throw new DOMException('blocked', 'SecurityError'); }, KEY);
  assert.deepEqual(withheld.load(), { ok: false, error: { kind: 'unavailable', reason: 'SecurityError' } });
  assert.deepEqual(withheld.save(SESSION), { ok: false, error: { kind: 'unavailable', reason: 'SecurityError' } });
});

test('a bug in the storage is not mistaken for a refusal', () => {
  const broken = sessionStore(() => { throw new TypeError('a bug'); }, KEY);
  assert.throws(() => broken.load(), TypeError);
});
