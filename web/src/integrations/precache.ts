import { createHash } from 'node:crypto';

export const WORKER_FILE = 'sw.js';

export interface BuiltFile {
  /** Output-relative path using '/' separators. */
  readonly path: string;
  readonly bytes: Uint8Array;
}

interface PrecacheEntry {
  readonly url: string;
  readonly integrity: string;
}

interface Precache {
  readonly entries: readonly PrecacheEntry[];
  readonly version: string;
}

// RFC 3986 unreserved segments only so browser URL encoding never diverges from cache keys.
const URL_SAFE_PATH = /^[A-Za-z0-9._~-]+(?:\/[A-Za-z0-9._~-]+)*$/;

// Excluded from precache; fetched online by app-store install dialogs only.
const STORE_ONLY = 'screenshots/';

function isServed(path: string): boolean {
  return (
    !path.endsWith('.map') &&
    path !== WORKER_FILE &&
    !path.startsWith(STORE_ONLY) &&
    !path.split('/').some((segment) => segment.startsWith('.'))
  );
}

/** Throws on non-URL-safe paths, duplicate paths, or missing index.html. */
export function precache(files: readonly BuiltFile[]): Precache {
  const served = files.filter((file) => isServed(file.path));
  for (const file of served) {
    if (!URL_SAFE_PATH.test(file.path)) throw new Error(`cannot precache '${file.path}': a served file's path must be URL-safe (letters, digits, - . _ ~)`);
  }
  if (!served.some((file) => file.path === 'index.html')) throw new Error('cannot precache a site without index.html: offline, the start page is what opens');
  const entries = served
    .map((file) => ({ url: file.path, integrity: `sha256-${createHash('sha256').update(file.bytes).digest('base64')}` }))
    .toSorted((a, b) => (a.url < b.url ? -1 : a.url > b.url ? 1 : 0));
  for (const [index, entry] of entries.entries()) {
    if (entries[index + 1]?.url === entry.url) throw new Error(`cannot precache '${entry.url}' twice`);
  }
  // Space and newline cannot appear in URL or SRI, making line framing unambiguous.
  const version = createHash('sha256').update(entries.map((entry) => `${entry.url} ${entry.integrity}\n`).join('')).digest('hex');
  return { entries, version };
}
