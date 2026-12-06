import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { READ_FORMATS, type ReadFormat } from '../../web/src/lib/formats.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '../..');
const READ_FORMAT_SET: ReadonlySet<string> = new Set(READ_FORMATS);

export interface CorpusEntry {
  readonly id: string;
  readonly format: ReadFormat;
  readonly kind: 'reference' | 'crafted';
  readonly fileName: string;
  bytes(): Uint8Array<ArrayBuffer>;
}

interface CorpusManifestEntry {
  readonly id: string;
  readonly format: ReadFormat;
  readonly kind: 'reference' | 'crafted';
  readonly fileName: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isReadFormat(value: unknown): value is ReadFormat {
  return typeof value === 'string' && READ_FORMAT_SET.has(value);
}

function toOwnedBytes(src: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(new ArrayBuffer(src.byteLength));
  out.set(src);
  return out;
}

function parseCorpusManifest(manifestPath: string): readonly CorpusManifestEntry[] {
  const parsed: unknown = JSON.parse(readFileSync(manifestPath, 'utf8'));
  if (!Array.isArray(parsed) || parsed.length === 0) {
    throw new Error(`corpus manifest '${manifestPath}' must be a non-empty JSON array`);
  }
  return parsed.map((raw, index): CorpusManifestEntry => {
    if (!isRecord(raw)) {
      throw new Error(`corpus manifest entry ${String(index)} is not an object`);
    }
    const id = raw['id'];
    const format = raw['format'];
    const kind = raw['kind'];
    const fileName = raw['fileName'];
    if (
      typeof id !== 'string' ||
      !isReadFormat(format) ||
      (kind !== 'reference' && kind !== 'crafted') ||
      typeof fileName !== 'string' ||
      fileName.length === 0
    ) {
      throw new Error(`corpus manifest entry ${String(index)} has invalid fields`);
    }
    return { id, format, kind, fileName };
  });
}

function fixturesComplete(repoRoot: string): boolean {
  const manifestPath = join(repoRoot, 'target/fixtures/corpus-manifest.json');
  const corpusDir = join(repoRoot, 'target/corpus');
  if (
    !existsSync(manifestPath) ||
    !existsSync(corpusDir) ||
    !existsSync(join(repoRoot, 'target/playback-walks.bin')) ||
    !existsSync(join(repoRoot, 'target/c-api-generated.bin')) ||
    !existsSync(join(repoRoot, 'target/fixtures/order-walk-cases.bin')) ||
    !existsSync(join(repoRoot, 'target/fixtures/large-20mb.xm'))
  ) {
    return false;
  }
  let manifest: readonly CorpusManifestEntry[];
  try {
    manifest = parseCorpusManifest(manifestPath);
  } catch {
    return false;
  }
  const presentFiles = new Set(
    readdirSync(corpusDir, { withFileTypes: true })
      .filter((entry) => entry.isFile())
      .map((entry) => entry.name),
  );
  if (presentFiles.size !== manifest.length) return false;
  return manifest.every((entry) => presentFiles.has(entry.fileName));
}

function runFixtureTool(repoRoot: string, args: readonly string[]): void {
  const res = spawnSync(
    'cargo',
    ['run', '--locked', '-p', 'lighttracker-fixtures', '--profile', 'program', '--', ...args],
    {
      cwd: repoRoot,
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'pipe'],
    },
  );
  if (res.error !== undefined) {
    throw new Error(`failed to run lighttracker-fixtures ${args.join(' ')}: ${res.error.message}`);
  }
  if (res.status !== 0) {
    throw new Error(
      `lighttracker-fixtures ${args.join(' ')} exited with status ${String(res.status)}:\n${res.stdout}\n${res.stderr}`,
    );
  }
}

export function ensureFixturesMaterialized(repoRoot: string = REPO_ROOT): void {
  if (fixturesComplete(repoRoot)) return;
  runFixtureTool(repoRoot, ['all', 'target']);
}

function loadCorpus(): readonly CorpusEntry[] {
  ensureFixturesMaterialized(REPO_ROOT);
  const manifestPath = join(REPO_ROOT, 'target/fixtures/corpus-manifest.json');
  const corpusDir = join(REPO_ROOT, 'target/corpus');
  const manifest = parseCorpusManifest(manifestPath);
  return manifest.map((entry): CorpusEntry => {
    let cached: Uint8Array<ArrayBuffer> | undefined;
    return {
      id: entry.id,
      format: entry.format,
      kind: entry.kind,
      fileName: entry.fileName,
      bytes(): Uint8Array<ArrayBuffer> {
        cached ??= toOwnedBytes(readFileSync(join(corpusDir, entry.fileName)));
        return toOwnedBytes(cached);
      },
    };
  });
}

export const CORPUS: readonly CorpusEntry[] = loadCorpus();

export function specialFixtureBytes(relPath: string): Uint8Array<ArrayBuffer> {
  const fullPath = join(REPO_ROOT, 'target/fixtures', relPath);
  if (!existsSync(fullPath)) {
    ensureFixturesMaterialized(REPO_ROOT);
  }
  return toOwnedBytes(readFileSync(fullPath));
}

export function writeCorpus(folder: string): readonly string[] {
  const targetFolder = resolve(folder);
  runFixtureTool(REPO_ROOT, ['corpus', targetFolder]);
  return CORPUS.map((entry) => join(folder, entry.fileName));
}
