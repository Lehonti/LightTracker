import type { EntryId } from '../lib/playlist/playlist.ts';
import type { SessionProblem } from '../lib/persist/session.ts';
import { err, ok, type Result } from '../lib/result.ts';

const FILES = 'files';
// Caps hanging IDB open (blocked upgrade or stalled disk).
const OPEN_DEADLINE_MS = 5000;

export type StoreError =
  | { readonly kind: 'unavailable'; readonly reason: string }
  /** Browser storage quota exceeded. */
  | { readonly kind: 'full' }
  /** Saved session record incompatible with this build. */
  | { readonly kind: 'unreadable'; readonly problem: SessionProblem };

function failure(error: DOMException | null, fallback: string): StoreError {
  if (error?.name === 'QuotaExceededError') return { kind: 'full' };
  return { kind: 'unavailable', reason: error?.name ?? fallback };
}

function settled(transaction: IDBTransaction): Promise<Result<undefined, StoreError>> {
  return new Promise((resolve) => {
    transaction.oncomplete = () => { resolve(ok(undefined)); };
    transaction.onabort = () => { resolve(err(failure(transaction.error, 'aborted'))); };
    transaction.onerror = () => { resolve(err(failure(transaction.error, 'failed'))); };
  });
}

function answer<T>(request: IDBRequest<T>): Promise<Result<T, StoreError>> {
  return new Promise((resolve) => {
    request.onsuccess = () => { resolve(ok(request.result)); };
    request.onerror = () => { resolve(err(failure(request.error, 'request failed'))); };
  });
}

export class Library {
  readonly #database: IDBDatabase;

  private constructor(database: IDBDatabase) {
    this.#database = database;
  }

  /** Opens IndexedDB `database` (scoped per deployment). */
  static open(database: string, timeoutMs = OPEN_DEADLINE_MS): Promise<Result<Library, StoreError>> {
    return new Promise((resolve, reject) => {
      if (!('indexedDB' in globalThis) || globalThis.indexedDB === undefined) {
        resolve(err({ kind: 'unavailable', reason: 'no IndexedDB' }));
        return;
      }
      let settled = false;
      const done = (outcome: Result<Library, StoreError>): boolean => {
        if (settled) return false;
        settled = true;
        clearTimeout(deadline);
        resolve(outcome);
        return true;
      };
      const deadline = setTimeout(() => { done(err({ kind: 'unavailable', reason: 'timeout' })); }, timeoutMs);
      let request: IDBOpenDBRequest;
      try {
        request = indexedDB.open(database, 1);
      } catch (error) {
        clearTimeout(deadline);
        if (!(error instanceof DOMException)) {
          settled = true;
          reject(error);
          return;
        }
        done(err({ kind: 'unavailable', reason: error.name }));
        return;
      }
      request.onupgradeneeded = () => {
        request.result.createObjectStore(FILES);
      };
      request.onsuccess = () => {
        const db = request.result;
        if (!done(ok(new Library(db)))) db.close();
      };
      request.onerror = () => { done(err(failure(request.error, 'open failed'))); };
      request.onblocked = () => { done(err({ kind: 'unavailable', reason: 'blocked' })); };
    });
  }

  close(): void {
    this.#database.close();
  }

  #transaction(stores: readonly string[], mode: IDBTransactionMode): Result<IDBTransaction, StoreError> {
    try {
      return ok(this.#database.transaction([...stores], mode));
    } catch (error) {
      if (error instanceof DOMException) return err({ kind: 'unavailable', reason: error.name });
      throw error;
    }
  }

  /** Atomically stores all files in one readwrite transaction. */
  async saveFiles(files: readonly { readonly id: EntryId; readonly file: Blob }[]): Promise<Result<undefined, StoreError>> {
    const transaction = this.#transaction([FILES], 'readwrite');
    if (!transaction.ok) return transaction;
    const store = transaction.value.objectStore(FILES);
    for (const { id, file } of files) store.put(file, id);
    return settled(transaction.value);
  }

  async readFile(id: EntryId): Promise<Result<Blob | undefined, StoreError>> {
    const transaction = this.#transaction([FILES], 'readonly');
    if (!transaction.ok) return transaction;
    const got = await answer<unknown>(transaction.value.objectStore(FILES).get(id));
    if (!got.ok) return got;
    return ok(got.value instanceof Blob ? got.value : undefined);
  }

  async forgetFiles(ids: readonly EntryId[]): Promise<Result<undefined, StoreError>> {
    const transaction = this.#transaction([FILES], 'readwrite');
    if (!transaction.ok) return transaction;
    const store = transaction.value.objectStore(FILES);
    for (const id of ids) store.delete(id);
    return settled(transaction.value);
  }
}
