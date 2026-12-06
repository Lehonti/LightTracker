import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Library } from './library.ts';

interface FakeRequest {
  result: { close(): void };
  error: DOMException | null;
  onupgradeneeded: (() => void) | null;
  onsuccess: (() => void) | null;
  onerror: (() => void) | null;
  onblocked: (() => void) | null;
}

function withFakeIndexedDb(openImpl: () => FakeRequest, run: () => Promise<void>): Promise<void> {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'indexedDB');
  Object.defineProperty(globalThis, 'indexedDB', {
    configurable: true,
    writable: true,
    value: { open: openImpl },
  });
  return run().finally(() => {
    if (previous === undefined) {
      Reflect.deleteProperty(globalThis, 'indexedDB');
    } else {
      Object.defineProperty(globalThis, 'indexedDB', previous);
    }
  });
}

test('Library.open closes a late IDBDatabase arriving after timeout or blocked', async () => {
  let closedCount = 0;
  let captured: FakeRequest | undefined;
  await withFakeIndexedDb(
    () => {
      captured = {
        result: { close() { closedCount += 1; } },
        error: null,
        onupgradeneeded: null,
        onsuccess: null,
        onerror: null,
        onblocked: null,
      };
      return captured;
    },
    async () => {
      const timedOut = await Library.open('test-db', 15);
      assert.deepEqual(timedOut, { ok: false, error: { kind: 'unavailable', reason: 'timeout' } });
      captured?.onsuccess?.();
      assert.equal(closedCount, 1);

      const blockedPromise = Library.open('test-db', 5000);
      captured?.onblocked?.();
      assert.deepEqual(await blockedPromise, { ok: false, error: { kind: 'unavailable', reason: 'blocked' } });
      captured?.onsuccess?.();
      assert.equal(closedCount, 2);
    },
  );
});

test('Library.open clears its deadline timer and rejects when indexedDB.open throws a non-DOMException', async () => {
  await withFakeIndexedDb(
    () => {
      throw new TypeError('unexpected host error');
    },
    async () => {
      await assert.rejects(() => Library.open('test-db', 60_000), /unexpected host error/);
    },
  );
});
