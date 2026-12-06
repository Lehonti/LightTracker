// Synchronous localStorage avoids losing quick reloads behind queued IndexedDB file writes.
import { parseSession, sessionRecord, type StoredSession } from '../lib/persist/session.ts';
import { err, ok, type Result } from '../lib/result.ts';
import type { StoreError } from './library.ts';

interface SessionStore {
  load(): Result<StoredSession | undefined, StoreError>;
  save(session: StoredSession): Result<undefined, StoreError>;
}

/** Converts storage `DOMException`s (`QuotaExceededError` -> `'full'`); rethrows non-DOMException errors. */
export function refused(error: unknown): StoreError {
  if (!(error instanceof DOMException)) throw error;
  return error.name === 'QuotaExceededError' ? { kind: 'full' } : { kind: 'unavailable', reason: error.name };
}

/** Calls `open()` lazily on each access: touching `localStorage` throws when site storage is blocked. */
export function sessionStore(open: () => Storage, key: string): SessionStore {
  return {
    load() {
      let text: string | null;
      try {
        text = open().getItem(key);
      } catch (error) {
        return err(refused(error));
      }
      if (text === null) return ok(undefined);
      let raw: unknown;
      try {
        raw = JSON.parse(text);
      } catch (error) {
        if (!(error instanceof SyntaxError)) throw error;
        return err({ kind: 'unreadable', problem: { kind: 'notASession' } });
      }
      const session = parseSession(raw);
      return session.ok ? ok(session.value) : err({ kind: 'unreadable', problem: session.error });
    },
    save(session) {
      try {
        open().setItem(key, JSON.stringify(sessionRecord(session)));
        return ok(undefined);
      } catch (error) {
        return err(refused(error));
      }
    },
  };
}
