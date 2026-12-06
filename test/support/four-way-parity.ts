import assert from 'node:assert/strict';
import { execFile, spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { mkdir, mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { chromium, type Page } from 'playwright';
import { PROCESSOR_NAME, STEREO_SEPARATION } from '../../web/src/lib/engine/protocol.ts';
import { EXPORT_RATE } from '../../web/src/lib/export/job.ts';
import { songTitle } from '../../web/src/lib/module.ts';
import { encoderOf } from './export.ts';
import { watchPolicy } from '../e2e/page.ts';
import { serve } from '../e2e/serve.ts';
import { withAstroBuildLock } from './astro-build-lock.ts';
import { modFilterSong } from './mod-filter-song.ts';
import { CORPUS, writeCorpus } from './corpus.ts';
import { playAsXm } from './play-as-xm.ts';
import { installStaged } from './staging.ts';
import { assertWasmBuildFresh, getShippedHost } from './wasm-host.ts';

const execFileAsync = promisify(execFile);

const WAV_HEADER_BYTES = 44;
const STEREO_I16_FRAME_BYTES = 4;
const STEREO_SIXTY = 60;

export interface RepoRootOptions {
  readonly repoRoot: string;
}

export interface FourWayCorpus100Result {
  readonly corpusTotal: number;
  readonly checkedCount: number;
  readonly warnedEntriesCount: number;
  readonly wavMismatches: readonly string[];
  readonly pcmMismatches: readonly string[];
  readonly factMismatches: readonly string[];
  readonly trailingSilenceViolations: readonly string[];
  readonly totalBytesCompared: number;
}

export interface Stereo60EntryResult {
  readonly id: string;
  readonly fileName: string;
  readonly threeWayAt60Matched: boolean;
  readonly cliLeftAt100Failed: boolean;
  readonly playerPortLeftAt100Failed: boolean;
  readonly standinLeftAt100Failed: boolean;
  readonly webWorkletAt60MatchedEngine: boolean;
  readonly webWorkletAt60MatchedThreeWayWav: boolean;
  readonly webUiExportAt60StayedAt100: boolean;
  readonly playerExportAt60StayedAt100: boolean;
  readonly mismatches: readonly string[];
}

export interface FourWayStereo60Result {
  readonly entriesChecked: number;
  readonly entries: readonly Stereo60EntryResult[];
  readonly allPassed: boolean;
}

export interface Stereo60ComparisonInput {
  readonly cliWav: Uint8Array;
  readonly playerPortWav: Uint8Array;
  readonly standinPcm: Uint8Array;
}

export interface Stereo60ComparisonResult {
  readonly matched: boolean;
  readonly mismatches: readonly string[];
}

export interface FourWayModFilterAndPlayAsResult {
  readonly a500MatchedFourWay: boolean;
  readonly a1200MatchedFourWay: boolean;
  readonly modFilterModesDistinctFromOffAndEachOther: boolean;
  readonly openmptMatchedFourWay: boolean;
  readonly openmptDistinctFromTracker: boolean;
  readonly mismatches: readonly string[];
}

interface TempBuiltSite {
  readonly outDir: string;
  readonly site: string;
  readonly inspectorWorkerFileName: string;
  readonly exportWorkerFileName: string;
  readonly workletFileName: string;
  readonly compilerWorkerFileName: string;
}

interface PageEntryResult {
  readonly index: number;
  readonly rawTitle: string;
  readonly displayTitle: string;
  readonly seconds: number;
  readonly warnings: readonly string[];
  readonly wavSha256: string;
  readonly pcmSha256: string;
  readonly wavBytes: number;
}

interface CliInfoRecord {
  readonly input: string;
  readonly title: string;
  readonly lengthSeconds: number;
  readonly warnings: readonly string[];
}

interface PlayerBatchRow {
  readonly index: number;
  readonly title: string;
  readonly durationSecs: number;
  readonly warnings: readonly string[];
  readonly exportWavSha256: string;
  readonly exportPcmSha256: string;
  readonly exportWavBytes: number;
  readonly portWavSha256: string;
  readonly portPcmSha256: string;
  readonly portWavBytes: number;
  readonly cutFrames: number;
  readonly trailingAllZero: boolean;
}

interface StandinInfo {
  readonly rawTitle: string;
  readonly displayTitle: string;
  readonly passFrames: number;
  readonly warningsCount: number;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function sha256Hex(bytes: Uint8Array): string {
  return createHash('sha256').update(bytes).digest('hex');
}

function camelToSnake(input: string): string {
  return input.replace(/[A-Z]/g, (ch) => `_${ch.toLowerCase()}`);
}

function validateAndSliceWavPcm(wav: Uint8Array, label: string): Uint8Array {
  if (wav.byteLength < WAV_HEADER_BYTES) {
    throw new Error(`${label} WAV shorter than 44 bytes (${String(wav.byteLength)})`);
  }
  const riff = Buffer.from(wav.subarray(0, 4)).toString('ascii');
  const wave = Buffer.from(wav.subarray(8, 12)).toString('ascii');
  const dataTag = Buffer.from(wav.subarray(36, 40)).toString('ascii');
  if (riff !== 'RIFF' || wave !== 'WAVE' || dataTag !== 'data') {
    throw new Error(`${label} WAV missing RIFF/WAVE/data header`);
  }
  const dataBytes = new DataView(wav.buffer, wav.byteOffset, wav.byteLength).getUint32(40, true);
  if (dataBytes !== wav.byteLength - WAV_HEADER_BYTES) {
    throw new Error(
      `${label} WAV data size mismatch: header=${String(dataBytes)} actual=${String(wav.byteLength - WAV_HEADER_BYTES)}`,
    );
  }
  return wav.subarray(WAV_HEADER_BYTES);
}

function describeFirstByteDiff(a: Uint8Array, b: Uint8Array, headerBytes: number): string | undefined {
  const minLen = Math.min(a.byteLength, b.byteLength);
  for (let i = 0; i < minLen; i += 1) {
    if (a[i] !== b[i]) {
      const frameDetail =
        i >= headerBytes
          ? `frame=${String(Math.floor((i - headerBytes) / STEREO_I16_FRAME_BYTES))}`
          : 'header';
      return `first diff at byte ${String(i)} (${frameDetail}): a=0x${(a[i] ?? 0).toString(16).padStart(2, '0')} b=0x${(b[i] ?? 0).toString(16).padStart(2, '0')} (len ${String(a.byteLength)} vs ${String(b.byteLength)})`;
    }
  }
  if (a.byteLength !== b.byteLength) {
    const frameDetail =
      minLen >= headerBytes
        ? `frame=${String(Math.floor((minLen - headerBytes) / STEREO_I16_FRAME_BYTES))}`
        : 'header';
    return `length mismatch at byte ${String(minLen)} (${frameDetail}): len ${String(a.byteLength)} vs ${String(b.byteLength)}`;
  }
  return undefined;
}

export function compareThreeAtStereo60(input: Stereo60ComparisonInput): Stereo60ComparisonResult {
  const mismatches: string[] = [];
  const cliPcm = validateAndSliceWavPcm(input.cliWav, 'CLI');
  const portPcm = validateAndSliceWavPcm(input.playerPortWav, 'player port');

  const cliVsPort = describeFirstByteDiff(input.cliWav, input.playerPortWav, WAV_HEADER_BYTES);
  if (cliVsPort !== undefined) {
    mismatches.push(`cliWav != playerPortWav: ${cliVsPort}`);
  }
  const cliVsStandin = describeFirstByteDiff(cliPcm, input.standinPcm, 0);
  if (cliVsStandin !== undefined) {
    mismatches.push(`cliPcm != standinPcm: ${cliVsStandin}`);
  }
  const portVsStandin = describeFirstByteDiff(portPcm, input.standinPcm, 0);
  if (portVsStandin !== undefined) {
    mismatches.push(`playerPortPcm != standinPcm: ${portVsStandin}`);
  }
  return { matched: mismatches.length === 0, mismatches };
}

function newestMtimeMs(repoRoot: string, relPaths: readonly string[]): number {
  let newest = 0;
  for (const rel of relPaths) {
    const abs = join(repoRoot, rel);
    if (!existsSync(abs)) continue;
    const st = statSync(abs);
    if (st.isDirectory()) {
      for (const child of readdirSync(abs, { recursive: true, encoding: 'utf8' })) {
        const childAbs = join(abs, child);
        const childStat = statSync(childAbs);
        if (childStat.isFile() && childStat.mtimeMs > newest) newest = childStat.mtimeMs;
      }
    } else if (st.mtimeMs > newest) {
      newest = st.mtimeMs;
    }
  }
  return newest;
}

function ensureStagedCargoExecutable(
  repoRoot: string,
  kind: 'bin' | 'test',
  pkg: string,
  targetName: string,
  stagedName: string,
  watchDirs: readonly string[],
): string {
  const staged = join(repoRoot, 'target/verify-bins', stagedName);
  const srcNewest = newestMtimeMs(repoRoot, [...watchDirs, 'Cargo.toml', 'Cargo.lock']);
  if (existsSync(staged) && statSync(staged).mtimeMs >= srcNewest) {
    return staged;
  }
  const args =
    kind === 'bin'
      ? ['build', '--locked', '--profile', 'program', '-p', pkg, '--bin', targetName, '--message-format=json']
      : ['test', '--locked', '--profile', 'program', '-p', pkg, '--test', targetName, '--no-run', '--message-format=json'];
  const build = spawnSync('cargo', args, {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (build.error !== undefined) throw build.error;
  if (build.status !== 0) {
    throw new Error(`cargo ${args.join(' ')} failed (${String(build.status)}):\n${build.stdout}\n${build.stderr}`);
  }
  let executable: string | undefined;
  for (const line of build.stdout.split('\n')) {
    const trimmed = line.trim();
    if (!trimmed.startsWith('{')) continue;
    let parsed: unknown;
    try {
      parsed = JSON.parse(trimmed);
    } catch {
      continue;
    }
    if (
      isRecord(parsed) &&
      parsed['reason'] === 'compiler-artifact' &&
      isRecord(parsed['target']) &&
      parsed['target']['name'] === targetName &&
      typeof parsed['executable'] === 'string'
    ) {
      executable = parsed['executable'];
    }
  }
  if (executable === undefined || !existsSync(executable)) {
    throw new Error(`could not locate built executable for ${pkg}/${targetName}`);
  }
  mkdirSync(join(repoRoot, 'target/verify-bins'), { recursive: true });
  installStaged(executable, staged);
  return staged;
}

function ensureCliBinary(repoRoot: string): string {
  return ensureStagedCargoExecutable(repoRoot, 'bin', 'lighttracker-cli', 'lighttracker', 'lighttracker', [
    'crates/lighttracker-engine',
    'crates/lighttracker-wav',
    'crates/lighttracker-transport',
    'crates/lighttracker-cli-core',
    'crates/lighttracker-cli',
  ]);
}

function ensurePlayerParityBinary(repoRoot: string): string {
  return ensureStagedCargoExecutable(
    repoRoot,
    'test',
    'lighttracker-gtk',
    'four_way_player',
    'gtk_four_way_player',
    [
      'crates/lighttracker-engine',
      'crates/lighttracker-wav',
      'crates/lighttracker-transport',
      'crates/lighttracker-app',
      'crates/lighttracker-gtk',
      'data',
    ],
  );
}

function ensureStandinSharedBinary(repoRoot: string): string {
  const verifyDir = join(repoRoot, 'target/verify-bins');
  const stagedBin = join(verifyDir, 'standin-shared');
  const stagedLib = join(verifyDir, 'liblighttracker_c.so');
  const srcNewest = newestMtimeMs(repoRoot, [
    'crates/lighttracker-engine',
    'crates/lighttracker-wav',
    'crates/lighttracker-c',
    'Cargo.toml',
    'Cargo.lock',
  ]);
  if (existsSync(stagedBin) && existsSync(stagedLib) && statSync(stagedBin).mtimeMs >= srcNewest) {
    return stagedBin;
  }
  const cargoRes = spawnSync(
    'cargo',
    ['rustc', '--locked', '--profile', 'library', '-p', 'lighttracker-c', '--crate-type', 'cdylib'],
    { cwd: repoRoot, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] },
  );
  if (cargoRes.error !== undefined) throw cargoRes.error;
  if (cargoRes.status !== 0) {
    throw new Error(`lighttracker-c build failed (${String(cargoRes.status)}):\n${cargoRes.stderr}`);
  }
  mkdirSync(verifyDir, { recursive: true });
  installStaged(join(repoRoot, 'target/library/liblighttracker_c.so'), stagedLib);
  const tmpBin = `${stagedBin}.tmp.${randomBytes(6).toString('hex')}`;
  try {
    const ccRes = spawnSync(
      'cc',
      [
        '-std=c99',
        '-Wall',
        '-Wextra',
        '-Wpedantic',
        '-Werror',
        `-I${join(repoRoot, 'crates/lighttracker-c/include')}`,
        join(repoRoot, 'crates/lighttracker-c/examples/standin.c'),
        `-L${verifyDir}`,
        '-llighttracker_c',
        '-Wl,-rpath,$ORIGIN',
        '-o',
        tmpBin,
      ],
      { cwd: repoRoot, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] },
    );
    if (ccRes.error !== undefined) throw ccRes.error;
    if (ccRes.status !== 0) {
      throw new Error(`cc standin-shared failed (${String(ccRes.status)}):\n${ccRes.stderr}`);
    }
    chmodSync(tmpBin, 0o755);
    renameSync(tmpBin, stagedBin);
  } catch (error) {
    rmSync(tmpBin, { force: true });
    throw error;
  }
  return stagedBin;
}

function runUtf8(
  command: string,
  args: readonly string[],
  cwd: string,
): { readonly status: number; readonly stdout: string; readonly stderr: string } {
  const res = spawnSync(command, [...args], {
    cwd,
    encoding: 'utf8',
    maxBuffer: 128 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.error !== undefined) throw res.error;
  return { status: res.status ?? -1, stdout: res.stdout, stderr: res.stderr };
}

function runBytes(
  command: string,
  args: readonly string[],
  cwd: string,
): { readonly status: number; readonly stdout: Uint8Array; readonly stderr: string } {
  const res = spawnSync(command, [...args], {
    cwd,
    maxBuffer: 256 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.error !== undefined) throw res.error;
  return {
    status: res.status ?? -1,
    stdout: new Uint8Array(res.stdout),
    stderr: res.stderr.toString('utf8'),
  };
}

function parseStandinInfo(stdout: string, fileName: string): StandinInfo {
  const normalized = stdout.replaceAll('\r\n', '\n');
  const titleMarker = '\ntitle=';
  const trackerMarker = '\ntracker=';
  const titleStart = normalized.indexOf(titleMarker);
  const trackerStart = normalized.indexOf(trackerMarker, titleStart >= 0 ? titleStart + titleMarker.length : 0);
  if (titleStart < 0 || trackerStart < 0) {
    throw new Error(`standin info output missing title/tracker markers:\n${stdout}`);
  }
  const rawTitle = normalized.slice(titleStart + titleMarker.length, trackerStart);
  const warnMatch = /\bwarnings=(\d+)\b/.exec(normalized);
  const framesMatch = /\bpass_frames=(\d+)\b/.exec(normalized);
  if (warnMatch?.[1] === undefined || framesMatch?.[1] === undefined) {
    throw new Error(`standin info output missing warnings or pass_frames:\n${stdout}`);
  }
  return {
    rawTitle,
    displayTitle: songTitle(rawTitle, fileName),
    passFrames: Number(framesMatch[1]),
    warningsCount: Number(warnMatch[1]),
  };
}

function runCliInfoAll(cliBin: string, corpusDir: string, fileNames: readonly string[]): readonly CliInfoRecord[] {
  const res = runUtf8(cliBin, ['info', '--format', 'json', ...fileNames], corpusDir);
  if (res.status !== 0) {
    throw new Error(`lighttracker info failed (${String(res.status)}):\n${res.stderr}`);
  }
  const parsed: unknown = JSON.parse(res.stdout);
  const rawList: readonly unknown[] = Array.isArray(parsed) ? parsed : isRecord(parsed) ? [parsed] : [];
  if (rawList.length === 0) {
    throw new Error('lighttracker info --format json returned no records');
  }
  return rawList.map((raw): CliInfoRecord => {
    if (
      !isRecord(raw) ||
      typeof raw['input'] !== 'string' ||
      typeof raw['title'] !== 'string' ||
      typeof raw['length_seconds'] !== 'number' ||
      !Array.isArray(raw['warnings'])
    ) {
      throw new Error(`unexpected CLI info record shape: ${JSON.stringify(raw)}`);
    }
    const warnings = raw['warnings'].map((w): string => {
      if (!isRecord(w) || typeof w['id'] !== 'string') {
        throw new Error(`unexpected CLI warning shape: ${JSON.stringify(w)}`);
      }
      return w['id'].replace(/^module\.warning\./, '');
    });
    return {
      input: raw['input'],
      title: raw['title'],
      lengthSeconds: raw['length_seconds'],
      warnings,
    };
  });
}

function runPlayerBatch100(playerBin: string, corpusPaths: readonly string[], tmpDir: string): readonly PlayerBatchRow[] {
  const listFile = join(tmpDir, 'corpus-list.txt');
  writeFileSync(listFile, `${corpusPaths.join('\n')}\n`, 'utf8');
  const res = runUtf8(playerBin, ['batch-100', listFile, join(tmpDir, 'player-tmp')], tmpDir);
  if (res.status !== 0) {
    throw new Error(`four_way_player batch-100 failed (${String(res.status)}):\n${res.stdout}\n${res.stderr}`);
  }
  const rows: PlayerBatchRow[] = [];
  for (const line of res.stdout.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed.startsWith('FOUR_WAY_PLAYER_ROW=')) continue;
    const obj: unknown = JSON.parse(trimmed.slice('FOUR_WAY_PLAYER_ROW='.length));
    if (
      !isRecord(obj) ||
      typeof obj['index'] !== 'number' ||
      typeof obj['title'] !== 'string' ||
      typeof obj['durationSecs'] !== 'number' ||
      !Array.isArray(obj['warnings']) ||
      !obj['warnings'].every((w) => typeof w === 'string') ||
      typeof obj['exportWavSha256'] !== 'string' ||
      typeof obj['exportPcmSha256'] !== 'string' ||
      typeof obj['exportWavBytes'] !== 'number' ||
      typeof obj['portWavSha256'] !== 'string' ||
      typeof obj['portPcmSha256'] !== 'string' ||
      typeof obj['portWavBytes'] !== 'number' ||
      typeof obj['cutFrames'] !== 'number' ||
      typeof obj['trailingAllZero'] !== 'boolean'
    ) {
      throw new Error(`malformed FOUR_WAY_PLAYER_ROW: ${trimmed}`);
    }
    rows.push({
      index: obj['index'],
      title: obj['title'],
      durationSecs: obj['durationSecs'],
      warnings: obj['warnings'],
      exportWavSha256: obj['exportWavSha256'],
      exportPcmSha256: obj['exportPcmSha256'],
      exportWavBytes: obj['exportWavBytes'],
      portWavSha256: obj['portWavSha256'],
      portPcmSha256: obj['portPcmSha256'],
      portWavBytes: obj['portWavBytes'],
      cutFrames: obj['cutFrames'],
      trailingAllZero: obj['trailingAllZero'],
    });
  }
  if (rows.length !== corpusPaths.length) {
    throw new Error(`expected ${String(corpusPaths.length)} FOUR_WAY_PLAYER_ROW lines, got ${String(rows.length)}`);
  }
  return rows;
}

async function withFreshTempSite<T>(
  repoRoot: string,
  run: (built: TempBuiltSite) => Promise<T>,
): Promise<T> {
  assertWasmBuildFresh();
  const astroRoot = join(repoRoot, 'web/.astro');
  await mkdir(astroRoot, { recursive: true });
  const outDir = await mkdtemp(join(astroRoot, 'four-way-parity-'));
  let closeServer: (() => Promise<void>) | undefined;
  try {
    const astroBin = join(repoRoot, 'node_modules/astro/bin/astro.mjs');
    await withAstroBuildLock(repoRoot, async () => {
      await execFileAsync(process.execPath, [astroBin, 'build', '--root', join(repoRoot, 'web'), '--outDir', outDir], {
        cwd: repoRoot,
        env: { ...process.env, ASTRO_TELEMETRY_DISABLED: '1', DO_NOT_TRACK: '1' },
        maxBuffer: 16 * 1024 * 1024,
      });
    });
    const assetsDir = join(outDir, '_astro');
    const assetFiles = readdirSync(assetsDir);
    const inspectorWorkerFileName = assetFiles.find((name) => /^inspector\.worker[.-].*\.js$/.test(name));
    const exportWorkerFileName = assetFiles.find((name) => /^export\.worker[.-].*\.js$/.test(name));
    const workletFileName = assetFiles.find((name) => /^worklet[.-].*\.js$/.test(name));
    const compilerWorkerFileName = assetFiles.find((name) => /^wasm-compiler\.worker[.-].*\.js$/.test(name));
    if (
      inspectorWorkerFileName === undefined ||
      exportWorkerFileName === undefined ||
      workletFileName === undefined ||
      compilerWorkerFileName === undefined
    ) {
      throw new Error(
        `missing expected worker assets in ${assetsDir}: inspector=${String(inspectorWorkerFileName)}, export=${String(exportWorkerFileName)}, worklet=${String(workletFileName)}, compiler=${String(compilerWorkerFileName)}`,
      );
    }
    const { server, site } = await serve(outDir, '/', 0);
    closeServer = () =>
      new Promise<void>((resolve, reject) => {
        server.close((error) => {
          if (error !== undefined) reject(error);
          else resolve();
        });
        server.closeAllConnections();
      });
    return await run({
      outDir,
      site,
      inspectorWorkerFileName,
      exportWorkerFileName,
      workletFileName,
      compilerWorkerFileName,
    });
  } finally {
    try {
      if (closeServer !== undefined) await closeServer();
    } finally {
      await rm(outDir, { recursive: true, force: true });
    }
  }
}

async function runBrowserCorpusInspectAndExport(
  built: TempBuiltSite,
  corpusItems: readonly { readonly fileName: string; readonly bytes: Uint8Array }[],
): Promise<readonly PageEntryResult[]> {
  const browser = await chromium.launch();
  try {
    const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, serviceWorkers: 'block' });
    let rawResults;
    try {
      await context.addInitScript(watchPolicy);
    await context.route('**/__four_way_corpus/*', (route) => {
      const url = new URL(route.request().url());
      const idx = Number.parseInt(url.pathname.slice(url.pathname.lastIndexOf('/') + 1), 10);
      const item = corpusItems[idx];
      if (item === undefined) return route.fulfill({ status: 404, body: 'not found' });
      return route.fulfill({
        status: 200,
        contentType: 'application/octet-stream',
        body: Buffer.from(item.bytes),
      });
    });

    const page = await context.newPage();
    await page.goto(built.site);

    const fileNames = corpusItems.map((item) => item.fileName);
    rawResults = await page.evaluate(
      async (args: {
        readonly inspectorUrl: string;
        readonly exportUrl: string;
        readonly fileNames: readonly string[];
      }) => {
        const toHex = (digest: ArrayBuffer): string =>
          Array.from(new Uint8Array(digest))
            .map((b) => b.toString(16).padStart(2, '0'))
            .join('');

        const inspectOne = (
          worker: Worker,
          id: number,
          file: File,
        ): Promise<{ readonly rawTitle: string; readonly seconds: number; readonly warnings: readonly string[] }> =>
          new Promise((resolve, reject) => {
            const onMsg = (ev: MessageEvent<unknown>): void => {
              const msg = ev.data as {
                readonly id?: number;
                readonly outcome?: {
                  readonly ok: boolean;
                  readonly value?: {
                    readonly parsed: {
                      readonly module: { readonly title: string };
                      readonly warnings: readonly { readonly kind: string }[];
                    };
                    readonly timeline: { readonly seconds: number };
                  };
                  readonly error?: unknown;
                };
              };
              if (msg.id !== id) return;
              worker.removeEventListener('message', onMsg);
              worker.removeEventListener('error', onErr);
              if (msg.outcome === undefined || !msg.outcome.ok || msg.outcome.value === undefined) {
                reject(new Error(`inspector failed on id=${String(id)}: ${JSON.stringify(msg.outcome)}`));
                return;
              }
              resolve({
                rawTitle: msg.outcome.value.parsed.module.title,
                seconds: msg.outcome.value.timeline.seconds,
                warnings: msg.outcome.value.parsed.warnings.map((w) => w.kind),
              });
            };
            const onErr = (ev: ErrorEvent): void => {
              worker.removeEventListener('message', onMsg);
              worker.removeEventListener('error', onErr);
              reject(new Error(ev.message || 'inspector worker error'));
            };
            worker.addEventListener('message', onMsg);
            worker.addEventListener('error', onErr);
            worker.postMessage({ id, kind: 'song', file, playAs: 'tracker' });
          });

        const exportOne = (
          worker: Worker,
          job: number,
          name: string,
          file: File,
        ): Promise<{ readonly wavSha256: string; readonly pcmSha256: string; readonly wavBytes: number }> =>
          new Promise((resolve, reject) => {
            const onMsg = (ev: MessageEvent<unknown>): void => {
              const msg = ev.data as {
                readonly kind?: string;
                readonly job?: number;
                readonly file?: Blob;
                readonly reason?: unknown;
              };
              if (msg.job !== job || msg.kind === 'exportProgress') return;
              worker.removeEventListener('message', onMsg);
              worker.removeEventListener('error', onErr);
              if (msg.kind !== 'exportDone' || !(msg.file instanceof Blob)) {
                reject(new Error(`export worker failed on job=${String(job)}: ${JSON.stringify(msg)}`));
                return;
              }
              msg.file
                .arrayBuffer()
                .then(async (buf) => {
                  const u8 = new Uint8Array(buf);
                  if (u8.byteLength < 44) throw new Error(`exported WAV shorter than 44 bytes (${String(u8.byteLength)})`);
                  const [wavDigest, pcmDigest] = await Promise.all([
                    crypto.subtle.digest('SHA-256', u8),
                    crypto.subtle.digest('SHA-256', u8.subarray(44)),
                  ]);
                  resolve({
                    wavSha256: toHex(wavDigest),
                    pcmSha256: toHex(pcmDigest),
                    wavBytes: u8.byteLength,
                  });
                })
                .catch(reject);
            };
            const onErr = (ev: ErrorEvent): void => {
              worker.removeEventListener('message', onMsg);
              worker.removeEventListener('error', onErr);
              reject(new Error(ev.message || 'export worker error'));
            };
            worker.addEventListener('message', onMsg);
            worker.addEventListener('error', onErr);
            worker.postMessage({
              kind: 'export',
              job,
              format: 'wav',
              songs: [{ name, file, muted: [], song: 0 }],
              interpolation: 'linear',
              modFilter: 'off',
              playAs: 'tracker',
            });
          });

        const inspectorWorker = new Worker(args.inspectorUrl, { type: 'module' });
        const exportWorkers = [
          new Worker(args.exportUrl, { type: 'module' }),
          new Worker(args.exportUrl, { type: 'module' }),
        ] as const;

        try {
          const out: {
            readonly index: number;
            readonly rawTitle: string;
            readonly seconds: number;
            readonly warnings: readonly string[];
            readonly wavSha256: string;
            readonly pcmSha256: string;
            readonly wavBytes: number;
          }[] = [];

          let cursor = 0;
          const runWorkerSlot = async (expWorker: Worker): Promise<void> => {
            while (cursor < args.fileNames.length) {
              const idx = cursor++;
              const name = args.fileNames[idx];
              if (name === undefined) break;
              const resp = await fetch(`/__four_way_corpus/${String(idx)}`);
              if (!resp.ok) throw new Error(`fetch /__four_way_corpus/${String(idx)} failed (${String(resp.status)})`);
              const buf = await resp.arrayBuffer();
              const file = new File([buf], name, { type: 'application/octet-stream' });
              const [inspected, exported] = await Promise.all([
                inspectOne(inspectorWorker, idx + 1, file),
                exportOne(expWorker, idx + 1, name, file),
              ]);
              out.push({
                index: idx,
                rawTitle: inspected.rawTitle,
                seconds: inspected.seconds,
                warnings: inspected.warnings,
                wavSha256: exported.wavSha256,
                pcmSha256: exported.pcmSha256,
                wavBytes: exported.wavBytes,
              });
            }
          };

          await Promise.all(exportWorkers.map((w) => runWorkerSlot(w)));
          out.sort((a, b) => a.index - b.index);
          return out;
        } finally {
          inspectorWorker.terminate();
          for (const w of exportWorkers) w.terminate();
        }
      },
      {
        inspectorUrl: `/_astro/${built.inspectorWorkerFileName}`,
        exportUrl: `/_astro/${built.exportWorkerFileName}`,
        fileNames,
      },
    );
    } finally {
      await context.close();
    }
    return rawResults.map((row): PageEntryResult => {
      const name = corpusItems[row.index]?.fileName ?? '';
      return {
        index: row.index,
        rawTitle: row.rawTitle,
        displayTitle: songTitle(row.rawTitle, name),
        seconds: row.seconds,
        warnings: row.warnings.map(camelToSnake),
        wavSha256: row.wavSha256,
        pcmSha256: row.pcmSha256,
        wavBytes: row.wavBytes,
      };
    });
  } finally {
    await browser.close();
  }
}

function encodePlanarFloatToWav(left: Float32Array, right: Float32Array): Uint8Array {
  const encoder = encoderOf('wav', EXPORT_RATE);
  try {
    const body = encoder.write(left, right);
    const done = encoder.finish();
    const out = new Uint8Array(done.head.byteLength + body.byteLength + done.tail.byteLength);
    out.set(done.head, 0);
    out.set(body, done.head.byteLength);
    out.set(done.tail, done.head.byteLength + body.byteLength);
    return out;
  } finally {
    encoder.free();
  }
}

function renderEngineFloatAt(
  bytes: Uint8Array,
  stereoPercent: number,
): { readonly frames: number; readonly left: Float32Array; readonly right: Float32Array } {
  const rust = getShippedHost();
  const opened = rust.openSong(bytes);
  if (!opened.ok) throw new Error(`rust openSong refused bytes: ${JSON.stringify(opened.error)}`);
  const song = opened.value;
  try {
    const pass = song.measure(EXPORT_RATE);
    const frames = pass.frames;
    const engine = song.engine({ sampleRate: EXPORT_RATE, mode: 'pass' });
    try {
      engine.setStereoSeparation(stereoPercent);
      const left = new Float32Array(frames);
      const right = new Float32Array(frames);
      const block = 8_192;
      let done = 0;
      while (done < frames) {
        const count = Math.min(block, frames - done);
        engine.render(left, right, count, done);
        done += count;
      }
      return { frames, left, right };
    } finally {
      engine.free();
    }
  } finally {
    song.free();
  }
}

async function captureDownloadBytes(page: Page, trigger: () => Promise<void>): Promise<Uint8Array> {
  const [download] = await Promise.all([page.waitForEvent('download'), trigger()]);
  const filePath = await download.path();
  return new Uint8Array(await readFile(filePath));
}


export async function verifyFourWayCorpusParityAt100(options: RepoRootOptions): Promise<FourWayCorpus100Result> {
  const { repoRoot } = options;
  const cliBin = ensureCliBinary(repoRoot);
  const playerBin = ensurePlayerParityBinary(repoRoot);
  const standinBin = ensureStandinSharedBinary(repoRoot);

  const scratch = mkdtempSync(join(tmpdir(), 'lt-four-way-100-'));
  try {
    const corpusDir = join(scratch, 'corpus');
    const cliWavDir = join(scratch, 'cli-wavs');
    const corpusPaths = writeCorpus(corpusDir);
    assert.equal(corpusPaths.length, CORPUS.length, 'writeCorpus materialized every corpus entry');

    const corpusItems = CORPUS.map((entry, idx) => {
      const filePath = corpusPaths[idx];
      if (filePath === undefined) throw new Error(`missing materialized path for index ${String(idx)}`);
      return {
        index: idx,
        id: entry.id,
        fileName: entry.fileName,
        filePath,
        bytes: new Uint8Array(readFileSync(filePath)),
      };
    });

    const cliRenderRes = runUtf8(cliBin, ['render', corpusDir, '--into', cliWavDir], scratch);
    if (cliRenderRes.status !== 0) {
      throw new Error(`lighttracker render failed (${String(cliRenderRes.status)}):\n${cliRenderRes.stderr}`);
    }
    const cliInfoRecords = runCliInfoAll(
      cliBin,
      corpusDir,
      corpusItems.map((item) => item.fileName),
    );
    const cliInfoByFile = new Map<string, CliInfoRecord>();
    for (const rec of cliInfoRecords) {
      cliInfoByFile.set(rec.input, rec);
    }

    const playerRows = runPlayerBatch100(playerBin, corpusPaths, scratch);

    const pageRows = await withFreshTempSite(repoRoot, async (built) =>
      await runBrowserCorpusInspectAndExport(built, corpusItems),
    );

    const wavMismatches: string[] = [];
    const pcmMismatches: string[] = [];
    const factMismatches: string[] = [];
    const trailingSilenceViolations: string[] = [];
    let warnedEntriesCount = 0;
    let totalBytesCompared = 0;

    for (const item of corpusItems) {
      const wavName = item.fileName.replace(/\.[^.]+$/, '.wav');
      const cliWav = new Uint8Array(readFileSync(join(cliWavDir, wavName)));
      const cliPcm = validateAndSliceWavPcm(cliWav, `CLI(${item.id})`);
      const cliWavSha = sha256Hex(cliWav);
      const cliPcmSha = sha256Hex(cliPcm);
      totalBytesCompared += cliWav.byteLength;

      const cliInfo = cliInfoByFile.get(item.fileName);
      if (cliInfo === undefined) {
        factMismatches.push(`${item.id}: missing CLI info record for ${item.fileName}`);
        continue;
      }

      const playerRow = playerRows[item.index];
      const pageRow = pageRows[item.index];
      if (playerRow === undefined || pageRow === undefined) {
        throw new Error(`missing player or page row at index ${String(item.index)}`);
      }

      const standinRender = runBytes(
        standinBin,
        ['render', item.filePath, '--format', 'i16', '--rate', String(EXPORT_RATE), '--block', '4096'],
        scratch,
      );
      if (standinRender.status !== 0) {
        throw new Error(`standin render failed on ${item.id}: ${standinRender.stderr}`);
      }
      const standinPcmSha = sha256Hex(standinRender.stdout);

      const standinInfoRes = runUtf8(
        standinBin,
        ['info', item.filePath, '--rate', String(EXPORT_RATE)],
        scratch,
      );
      if (standinInfoRes.status !== 0) {
        throw new Error(`standin info failed on ${item.id}: ${standinInfoRes.stderr}`);
      }
      const standinInfo = parseStandinInfo(standinInfoRes.stdout, item.fileName);

      if (pageRow.wavSha256 !== cliWavSha || pageRow.wavBytes !== cliWav.byteLength) {
        wavMismatches.push(
          `${item.id}: web export (${pageRow.wavSha256}, ${String(pageRow.wavBytes)}B) != cli (${cliWavSha}, ${String(cliWav.byteLength)}B)`,
        );
      }
      if (playerRow.portWavSha256 !== cliWavSha || playerRow.portWavBytes !== cliWav.byteLength) {
        const dumpPath = join(scratch, `mismatch-port-${String(item.index)}.wav`);
        runUtf8(playerBin, ['single', item.filePath, '100', dumpPath], scratch);
        const detail = existsSync(dumpPath)
          ? describeFirstByteDiff(cliWav, new Uint8Array(readFileSync(dumpPath)), WAV_HEADER_BYTES) ?? 'hash-only'
          : 'no-dump';
        wavMismatches.push(`${item.id}: player port != cli (${detail})`);
      }
      if (playerRow.exportWavSha256 !== cliWavSha || playerRow.exportWavBytes !== cliWav.byteLength) {
        const portDump = join(scratch, `mismatch-p-${String(item.index)}.wav`);
        const expDump = join(scratch, `mismatch-exp-${String(item.index)}.wav`);
        runUtf8(playerBin, ['single', item.filePath, '100', portDump, expDump], scratch);
        const detail = existsSync(expDump)
          ? describeFirstByteDiff(cliWav, new Uint8Array(readFileSync(expDump)), WAV_HEADER_BYTES) ?? 'hash-only'
          : 'no-dump';
        wavMismatches.push(`${item.id}: player export != cli (${detail})`);
      }
      if (!playerRow.trailingAllZero) {
        trailingSilenceViolations.push(`${item.id}: non-zero sample after transport Ended cut at frame ${String(playerRow.cutFrames)}`);
      }

      if (
        standinPcmSha !== cliPcmSha ||
        pageRow.pcmSha256 !== cliPcmSha ||
        playerRow.portPcmSha256 !== cliPcmSha ||
        playerRow.exportPcmSha256 !== cliPcmSha
      ) {
        const diff = describeFirstByteDiff(cliPcm, standinRender.stdout, 0) ?? 'hash mismatch with web/player PCM';
        pcmMismatches.push(`${item.id}: ${diff}`);
      }

      if (pageRow.warnings.length > 0) warnedEntriesCount += 1;
      const expectedFrames = cliPcm.byteLength / STEREO_I16_FRAME_BYTES;
      const standinSeconds = standinInfo.passFrames / EXPORT_RATE;
      if (
        pageRow.rawTitle !== standinInfo.rawTitle ||
        pageRow.displayTitle !== cliInfo.title ||
        pageRow.displayTitle !== playerRow.title ||
        pageRow.displayTitle !== standinInfo.displayTitle
      ) {
        factMismatches.push(
          `${item.id}: title mismatch web=${JSON.stringify(pageRow.displayTitle)} cli=${JSON.stringify(cliInfo.title)} player=${JSON.stringify(playerRow.title)} c=${JSON.stringify(standinInfo.displayTitle)} (raw web=${JSON.stringify(pageRow.rawTitle)} c=${JSON.stringify(standinInfo.rawTitle)})`,
        );
      }
      if (
        !Object.is(pageRow.seconds, cliInfo.lengthSeconds) ||
        !Object.is(pageRow.seconds, playerRow.durationSecs) ||
        !Object.is(pageRow.seconds, standinSeconds) ||
        standinInfo.passFrames !== expectedFrames ||
        playerRow.cutFrames !== expectedFrames
      ) {
        factMismatches.push(
          `${item.id}: length mismatch web=${String(pageRow.seconds)} cli=${String(cliInfo.lengthSeconds)} player=${String(playerRow.durationSecs)} c=${String(standinSeconds)} (frames c=${String(standinInfo.passFrames)} cut=${String(playerRow.cutFrames)} wav=${String(expectedFrames)})`,
        );
      }
      const webWarnJson = JSON.stringify(pageRow.warnings);
      const cliWarnJson = JSON.stringify(cliInfo.warnings);
      const playerWarnJson = JSON.stringify(playerRow.warnings);
      if (
        webWarnJson !== cliWarnJson ||
        webWarnJson !== playerWarnJson ||
        standinInfo.warningsCount !== pageRow.warnings.length
      ) {
        factMismatches.push(
          `${item.id}: warnings mismatch web=${webWarnJson} cli=${cliWarnJson} player=${playerWarnJson} c_count=${String(standinInfo.warningsCount)}`,
        );
      }
    }

    return {
      corpusTotal: CORPUS.length,
      checkedCount: corpusItems.length,
      warnedEntriesCount,
      wavMismatches,
      pcmMismatches,
      factMismatches,
      trailingSilenceViolations,
      totalBytesCompared,
    };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}


export async function verifyFourWayStereo60AndNegativeControl(
  options: RepoRootOptions,
): Promise<FourWayStereo60Result> {
  const { repoRoot } = options;
  const cliBin = ensureCliBinary(repoRoot);
  const playerBin = ensurePlayerParityBinary(repoRoot);
  const standinBin = ensureStandinSharedBinary(repoRoot);

  const picked: {
    readonly id: string;
    readonly fileName: string;
    readonly bytes: Uint8Array;
    readonly engine60: ReturnType<typeof renderEngineFloatAt>;
    readonly engine100: ReturnType<typeof renderEngineFloatAt>;
  }[] = [];
  for (const entry of CORPUS) {
    if (picked.length >= 2) break;
    if (entry.kind !== 'crafted') continue;
    const bytes = new Uint8Array(entry.bytes());
    const engine100 = renderEngineFloatAt(bytes, STEREO_SEPARATION.neutral);
    let maxLrDiff = 0;
    for (let i = 0; i < engine100.left.length; i += 1) {
      const diff = Math.abs((engine100.left[i] ?? 0) - (engine100.right[i] ?? 0));
      if (diff > maxLrDiff) maxLrDiff = diff;
    }
    if (maxLrDiff <= 0.05) continue;
    const engine60 = renderEngineFloatAt(bytes, STEREO_SIXTY);
    const wav100 = encodePlanarFloatToWav(engine100.left, engine100.right);
    const wav60 = encodePlanarFloatToWav(engine60.left, engine60.right);
    if (Buffer.compare(wav60, wav100) !== 0) {
      picked.push({ id: entry.id, fileName: entry.fileName, bytes, engine60, engine100 });
    }
  }
  assert.equal(picked.length, 2, 'premise: found two stereo-differing corpus entries');

  const scratch = mkdtempSync(join(tmpdir(), 'lt-four-way-60-'));
  try {
    const entries = await withFreshTempSite(repoRoot, async (built) => {
      const browser = await chromium.launch();
      try {
        const out: Stereo60EntryResult[] = [];
        for (const [idx, item] of picked.entries()) {
          const songPath = join(scratch, `${String(idx)}-${item.fileName}`);
          writeFileSync(songPath, item.bytes);

          const cli60Path = join(scratch, `cli-${String(idx)}-60.wav`);
          const cli100Path = join(scratch, `cli-${String(idx)}-100.wav`);
          const cli60Res = runUtf8(
            cliBin,
            ['render', songPath, '--stereo-separation', String(STEREO_SIXTY), '--output', cli60Path],
            scratch,
          );
          if (cli60Res.status !== 0) throw new Error(`CLI 60% failed: ${cli60Res.stderr}`);
          const cli100Res = runUtf8(
            cliBin,
            ['render', songPath, '--stereo-separation', '100', '--output', cli100Path],
            scratch,
          );
          if (cli100Res.status !== 0) throw new Error(`CLI 100% failed: ${cli100Res.stderr}`);
          const cli60Wav = new Uint8Array(readFileSync(cli60Path));
          const cli100Wav = new Uint8Array(readFileSync(cli100Path));

          const port60Path = join(scratch, `port-${String(idx)}-60.wav`);
          const exportAt60Path = join(scratch, `player-export-${String(idx)}-at60.wav`);
          const port100Path = join(scratch, `port-${String(idx)}-100.wav`);
          const p60Res = runUtf8(
            playerBin,
            ['single', songPath, String(STEREO_SIXTY), port60Path, exportAt60Path],
            scratch,
          );
          if (p60Res.status !== 0) throw new Error(`player 60% failed: ${p60Res.stderr}`);
          const p100Res = runUtf8(playerBin, ['single', songPath, '100', port100Path], scratch);
          if (p100Res.status !== 0) throw new Error(`player 100% failed: ${p100Res.stderr}`);
          const port60Wav = new Uint8Array(readFileSync(port60Path));
          const playerExportAt60Wav = new Uint8Array(readFileSync(exportAt60Path));
          const port100Wav = new Uint8Array(readFileSync(port100Path));

          const c60Res = runBytes(
            standinBin,
            ['render', songPath, '--format', 'i16', '--rate', String(EXPORT_RATE), '--stereo', String(STEREO_SIXTY), '--block', '4096'],
            scratch,
          );
          if (c60Res.status !== 0) throw new Error(`standin 60% failed: ${c60Res.stderr}`);
          const c100Res = runBytes(
            standinBin,
            ['render', songPath, '--format', 'i16', '--rate', String(EXPORT_RATE), '--stereo', '100', '--block', '4096'],
            scratch,
          );
          if (c100Res.status !== 0) throw new Error(`standin 100% failed: ${c100Res.stderr}`);

          const pos = compareThreeAtStereo60({
            cliWav: cli60Wav,
            playerPortWav: port60Wav,
            standinPcm: c60Res.stdout,
          });
          const negCli = compareThreeAtStereo60({
            cliWav: cli100Wav,
            playerPortWav: port60Wav,
            standinPcm: c60Res.stdout,
          });
          const negPort = compareThreeAtStereo60({
            cliWav: cli60Wav,
            playerPortWav: port100Wav,
            standinPcm: c60Res.stdout,
          });
          const negStandin = compareThreeAtStereo60({
            cliWav: cli60Wav,
            playerPortWav: port60Wav,
            standinPcm: c100Res.stdout,
          });

          const workletCtx = await browser.newContext({ viewport: { width: 1280, height: 800 }, serviceWorkers: 'block' });
          let renderedWorklet;
          try {
            await workletCtx.route('**/__stereo60_song', (route) =>
              route.fulfill({
                status: 200,
                contentType: 'application/octet-stream',
                body: Buffer.from(item.bytes),
              }),
            );
            const workletPage = await workletCtx.newPage();
            await workletPage.goto(built.site);

            renderedWorklet = await workletPage.evaluate(
            async (args: {
              readonly compilerUrl: string;
              readonly workletUrl: string;
              readonly procName: string;
              readonly frames: number;
              readonly sampleRate: number;
              readonly stereoPercent: number;
            }) => {
              const compiled = await new Promise<WebAssembly.Module>((resolve, reject) => {
                const worker = new Worker(args.compilerUrl, { type: 'module' });
                worker.onmessage = (ev: MessageEvent<{ readonly ok: boolean; readonly module?: WebAssembly.Module; readonly reason?: string }>) => {
                  worker.terminate();
                  if (ev.data.ok && ev.data.module instanceof WebAssembly.Module) resolve(ev.data.module);
                  else reject(new Error(`compiler worker failed: ${String(ev.data.reason)}`));
                };
                worker.onerror = (ev) => {
                  worker.terminate();
                  reject(new Error(ev.message || 'compiler worker error'));
                };
                worker.postMessage('compile');
              });

              const resp = await fetch('/__stereo60_song');
              if (!resp.ok) throw new Error('failed to fetch /__stereo60_song');
              const raw = await resp.arrayBuffer();

              const ctx = new OfflineAudioContext(2, args.frames, args.sampleRate);
              await ctx.audioWorklet.addModule(args.workletUrl);
              const node = new AudioWorkletNode(ctx, args.procName, {
                numberOfInputs: 0,
                numberOfOutputs: 1,
                outputChannelCount: [2],
                processorOptions: { engineModule: compiled, reportReady: true },
              });
              node.connect(ctx.destination);

              const waitFor = (kind: string): Promise<void> =>
                new Promise((resolve, reject) => {
                  const timer = setTimeout(() => {
                    reject(new Error(`worklet timed out waiting for ${kind}`));
                  }, 20_000);
                  node.onprocessorerror = () => {
                    clearTimeout(timer);
                    reject(new Error('worklet processor error'));
                  };
                  node.port.onmessage = (ev: MessageEvent<{ readonly kind: string }>) => {
                    if (ev.data.kind === 'refused' || ev.data.kind === 'trapped') {
                      clearTimeout(timer);
                      reject(new Error(`worklet reported ${ev.data.kind}`));
                    } else if (ev.data.kind === kind) {
                      clearTimeout(timer);
                      resolve();
                    }
                  };
                });

              await waitFor('ready');
              node.port.postMessage({ kind: 'stereoSeparation', percent: args.stereoPercent });
              const loaded = waitFor('loaded');
              const bytes = new Uint8Array(raw);
              node.port.postMessage({ kind: 'load', id: 1, bytes, mode: 'pass', song: 0, playAs: 'tracker' }, [bytes.buffer]);
              await loaded;
              const synced = waitFor('view');
              node.port.postMessage({ kind: 'play' });
              node.port.postMessage({ kind: 'seekTime', seconds: 0 });
              await synced;

              const buf = await ctx.startRendering();
              node.port.postMessage({ kind: 'unload' });
              node.disconnect();
              const left = buf.getChannelData(0);
              const right = buf.getChannelData(1);
              return {
                leftB64: btoa(
                  Array.from(new Uint8Array(left.buffer, left.byteOffset, left.byteLength), (b) =>
                    String.fromCharCode(b),
                  ).join(''),
                ),
                rightB64: btoa(
                  Array.from(new Uint8Array(right.buffer, right.byteOffset, right.byteLength), (b) =>
                    String.fromCharCode(b),
                  ).join(''),
                ),
              };
            },
            {
              compilerUrl: `/_astro/${built.compilerWorkerFileName}`,
              workletUrl: `/_astro/${built.workletFileName}`,
              procName: PROCESSOR_NAME,
              frames: item.engine60.frames,
              sampleRate: EXPORT_RATE,
              stereoPercent: STEREO_SIXTY,
            },
          );
          } finally {
            await workletCtx.close();
          }

          const workletLeftBytes = Buffer.from(renderedWorklet.leftB64, 'base64');
          const workletRightBytes = Buffer.from(renderedWorklet.rightB64, 'base64');
          const workletLeft = new Float32Array(
            workletLeftBytes.buffer,
            workletLeftBytes.byteOffset,
            workletLeftBytes.byteLength / 4,
          );
          const workletRight = new Float32Array(
            workletRightBytes.buffer,
            workletRightBytes.byteOffset,
            workletRightBytes.byteLength / 4,
          );
          const workletLeftDiff = describeFirstByteDiff(
            workletLeftBytes,
            new Uint8Array(item.engine60.left.buffer, item.engine60.left.byteOffset, item.engine60.left.byteLength),
            0,
          );
          const workletRightDiff = describeFirstByteDiff(
            workletRightBytes,
            new Uint8Array(item.engine60.right.buffer, item.engine60.right.byteOffset, item.engine60.right.byteLength),
            0,
          );
          const workletChangedFrom100 =
            describeFirstByteDiff(
              workletLeftBytes,
              new Uint8Array(item.engine100.left.buffer, item.engine100.left.byteOffset, item.engine100.left.byteLength),
              0,
            ) !== undefined ||
            describeFirstByteDiff(
              workletRightBytes,
              new Uint8Array(
                item.engine100.right.buffer,
                item.engine100.right.byteOffset,
                item.engine100.right.byteLength,
              ),
              0,
            ) !== undefined;
          const webWorkletAt60MatchedEngine =
            workletLeftDiff === undefined && workletRightDiff === undefined && workletChangedFrom100;
          const workletQuantized60Wav = encodePlanarFloatToWav(workletLeft, workletRight);
          const workletWavDiff = describeFirstByteDiff(workletQuantized60Wav, cli60Wav, WAV_HEADER_BYTES);
          const webWorkletAt60MatchedThreeWayWav = workletWavDiff === undefined;

          const uiCtx = await browser.newContext({ viewport: { width: 1280, height: 800 }, acceptDownloads: true });
          let webUiExportAt60: Uint8Array;
          try {
            await uiCtx.addInitScript(watchPolicy);
            const uiPage = await uiCtx.newPage();
            await uiPage.goto(built.site);
            const slider = uiPage.getByRole('slider', { name: 'Stereo separation' });
            await slider.focus();
            await uiPage.keyboard.press('ArrowLeft');
            await uiPage.keyboard.press('ArrowLeft');
            await uiPage.locator('#separation[aria-valuetext="60%"]').waitFor({ state: 'attached' });
            await uiPage.setInputFiles('#files-input', {
              name: item.fileName,
              mimeType: 'application/octet-stream',
              buffer: Buffer.from(item.bytes),
            });
            await uiPage.locator('#export-button:not([disabled])').waitFor();
            webUiExportAt60 = await captureDownloadBytes(uiPage, async () => {
              await uiPage.click('#export-button');
              await uiPage.locator('#export-dialog[open][data-step="choosing"]').waitFor();
              await uiPage.click('#export-choice-wav');
            });
          } finally {
            await uiCtx.close();
          }

          const webUiExportDiff = describeFirstByteDiff(webUiExportAt60, cli100Wav, WAV_HEADER_BYTES);
          const playerExportDiff = describeFirstByteDiff(playerExportAt60Wav, cli100Wav, WAV_HEADER_BYTES);
          const webUiExportAt60StayedAt100 =
            webUiExportDiff === undefined && Buffer.compare(webUiExportAt60, cli60Wav) !== 0;
          const playerExportAt60StayedAt100 =
            playerExportDiff === undefined && Buffer.compare(playerExportAt60Wav, cli60Wav) !== 0;

          const entryMismatches = [...pos.mismatches];
          if (!webWorkletAt60MatchedEngine) {
            entryMismatches.push(
              `web worklet 60% frames != engine 60% (L=${workletLeftDiff ?? 'ok'}, R=${workletRightDiff ?? 'ok'}, diffFrom100=${String(workletChangedFrom100)})`,
            );
          }
          if (workletWavDiff !== undefined) {
            entryMismatches.push(`web worklet 60% quantized WAV != CLI 60% WAV (${workletWavDiff})`);
          }
          if (!webUiExportAt60StayedAt100) {
            entryMismatches.push(`web UI export at 60% did not stay at 100% (${webUiExportDiff ?? 'matched 60%'})`);
          }
          if (!playerExportAt60StayedAt100) {
            entryMismatches.push(
              `player export at 60% did not stay at 100% (${playerExportDiff ?? 'matched 60%'})`,
            );
          }

          out.push({
            id: item.id,
            fileName: item.fileName,
            threeWayAt60Matched: pos.matched,
            cliLeftAt100Failed: !negCli.matched && negCli.mismatches.length > 0,
            playerPortLeftAt100Failed: !negPort.matched && negPort.mismatches.length > 0,
            standinLeftAt100Failed: !negStandin.matched && negStandin.mismatches.length > 0,
            webWorkletAt60MatchedEngine,
            webWorkletAt60MatchedThreeWayWav,
            webUiExportAt60StayedAt100,
            playerExportAt60StayedAt100,
            mismatches: entryMismatches,
          });
        }
        return out;
      } finally {
        await browser.close();
      }
    });

    const allPassed =
      entries.length === 2 &&
      entries.every(
        (e) =>
          e.threeWayAt60Matched &&
          e.cliLeftAt100Failed &&
          e.playerPortLeftAt100Failed &&
          e.standinLeftAt100Failed &&
          e.webWorkletAt60MatchedEngine &&
          e.webWorkletAt60MatchedThreeWayWav &&
          e.webUiExportAt60StayedAt100 &&
          e.playerExportAt60StayedAt100 &&
          e.mismatches.length === 0,
      );

    return { entriesChecked: entries.length, entries, allPassed };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}


export async function verifyFourWayModFilterAndPlayAs(
  options: RepoRootOptions,
): Promise<FourWayModFilterAndPlayAsResult> {
  const { repoRoot } = options;
  const cliBin = ensureCliBinary(repoRoot);
  const playerBin = ensurePlayerParityBinary(repoRoot);
  const standinBin = ensureStandinSharedBinary(repoRoot);

  const modBytes = modFilterSong();
  const xmBytes = playAsXm();
  const scratch = mkdtempSync(join(tmpdir(), 'lt-four-way-modes-'));
  try {
    const modPath = join(scratch, 'amiga-filter.mod');
    const xmPath = join(scratch, 'play-as.xm');
    writeFileSync(modPath, modBytes);
    writeFileSync(xmPath, xmBytes);

    const mismatches: string[] = [];

    const checkFourWay = (
      label: string,
      cliWav: Uint8Array,
      webWav: Uint8Array,
      playerPortWav: Uint8Array,
      playerExportWav: Uint8Array,
      standinPcm: Uint8Array,
    ): boolean => {
      const cliPcm = validateAndSliceWavPcm(cliWav, `${label} CLI`);
      const diffs = [
        ['web export != CLI', describeFirstByteDiff(webWav, cliWav, WAV_HEADER_BYTES)],
        ['player port != CLI', describeFirstByteDiff(playerPortWav, cliWav, WAV_HEADER_BYTES)],
        ['player export != CLI', describeFirstByteDiff(playerExportWav, cliWav, WAV_HEADER_BYTES)],
        ['C stand-in PCM != CLI PCM', describeFirstByteDiff(standinPcm, cliPcm, 0)],
      ] as const;
      let ok = true;
      for (const [desc, diff] of diffs) {
        if (diff !== undefined) {
          mismatches.push(`${label}: ${desc} (${diff})`);
          ok = false;
        }
      }
      return ok;
    };

    const runCli = (args: readonly string[], outPath: string, label: string): Uint8Array => {
      const res = runUtf8(cliBin, [...args, '--output', outPath], scratch);
      if (res.status !== 0) throw new Error(`${label} CLI failed (${String(res.status)}): ${res.stderr}`);
      return new Uint8Array(readFileSync(outPath));
    };

    const cliOffWav = runCli(['render', modPath, '--mod-filter', 'off'], join(scratch, 'cli-mod-filter-off.wav'), 'amiga off');
    const cliA500Wav = runCli(['render', modPath, '--mod-filter', 'a500'], join(scratch, 'cli-mod-filter-a500.wav'), 'amiga a500');
    const cliA1200Wav = runCli(
      ['render', modPath, '--mod-filter', 'a1200'],
      join(scratch, 'cli-mod-filter-a1200.wav'),
      'amiga a1200',
    );
    const cliTrackerWav = runCli(
      ['render', xmPath, '--play-as', 'tracker'],
      join(scratch, 'cli-play-as-tracker.wav'),
      'play-as tracker',
    );
    const cliOpenmptWav = runCli(
      ['render', xmPath, '--play-as', 'openmpt'],
      join(scratch, 'cli-play-as-openmpt.wav'),
      'play-as openmpt',
    );

    const runPlayer = (
      songPath: string,
      tag: string,
      extraFlags: readonly string[],
    ): { readonly portWav: Uint8Array; readonly exportWav: Uint8Array } => {
      const portPath = join(scratch, `player-port-${tag}.wav`);
      const exportPath = join(scratch, `player-export-${tag}.wav`);
      const res = runUtf8(playerBin, ['single', songPath, '100', portPath, exportPath, ...extraFlags], scratch);
      if (res.status !== 0) throw new Error(`player ${tag} failed (${String(res.status)}): ${res.stderr}`);
      return {
        portWav: new Uint8Array(readFileSync(portPath)),
        exportWav: new Uint8Array(readFileSync(exportPath)),
      };
    };

    const playerA500 = runPlayer(modPath, 'a500', ['--mod-filter', 'a500']);
    const playerA1200 = runPlayer(modPath, 'a1200', ['--mod-filter', 'a1200']);
    const playerOpenmpt = runPlayer(xmPath, 'openmpt', ['--play-as', 'openmpt']);

    const runStandin = (songPath: string, extraFlags: readonly string[], label: string): Uint8Array => {
      const res = runBytes(
        standinBin,
        ['render', songPath, '--format', 'i16', '--rate', String(EXPORT_RATE), '--block', '4096', ...extraFlags],
        scratch,
      );
      if (res.status !== 0) throw new Error(`standin ${label} failed (${String(res.status)}): ${res.stderr}`);
      return res.stdout;
    };

    const standinA500Pcm = runStandin(modPath, ['--mod-filter', 'a500'], 'amiga a500');
    const standinA1200Pcm = runStandin(modPath, ['--mod-filter', 'a1200'], 'amiga a1200');
    const standinOpenmptPcm = runStandin(xmPath, ['--play-as', 'openmpt'], 'play-as openmpt');

    const { webA500Wav, webA1200Wav, webOpenmptWav } = await withFreshTempSite(repoRoot, async (built) => {
      const browser = await chromium.launch();
      try {
        const exportFromWeb = async (
          fileName: string,
          bytes: Uint8Array,
          radioName: string,
          checkedSelector: string,
        ): Promise<Uint8Array> => {
          const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, acceptDownloads: true });
          await ctx.addInitScript(watchPolicy);
          try {
            const page = await ctx.newPage();
            await page.goto(built.site);
            await page.getByRole('radio', { name: radioName }).click();
            await page.locator(checkedSelector).waitFor({ state: 'attached' });
            await page.setInputFiles('#files-input', {
              name: fileName,
              mimeType: 'application/octet-stream',
              buffer: Buffer.from(bytes),
            });
            await page.locator('#export-button:not([disabled])').waitFor();
            return await captureDownloadBytes(page, async () => {
              await page.click('#export-button');
              await page.locator('#export-dialog[open][data-step="choosing"]').waitFor();
              await page.click('#export-choice-wav');
            });
          } finally {
            await ctx.close();
          }
        };

        return {
          webA500Wav: await exportFromWeb('amiga-filter.mod', modBytes, 'A500', '#mod-filter-a500:checked'),
          webA1200Wav: await exportFromWeb('amiga-filter.mod', modBytes, 'A1200', '#mod-filter-a1200:checked'),
          webOpenmptWav: await exportFromWeb('play-as.xm', xmBytes, 'OpenMPT', '#play-as-openmpt:checked'),
        };
      } finally {
        await browser.close();
      }
    });

    const a500MatchedFourWay = checkFourWay(
      'amiga a500',
      cliA500Wav,
      webA500Wav,
      playerA500.portWav,
      playerA500.exportWav,
      standinA500Pcm,
    );
    const a1200MatchedFourWay = checkFourWay(
      'amiga a1200',
      cliA1200Wav,
      webA1200Wav,
      playerA1200.portWav,
      playerA1200.exportWav,
      standinA1200Pcm,
    );
    const modFilterModesDistinctFromOffAndEachOther =
      Buffer.compare(cliA500Wav, cliOffWav) !== 0 &&
      Buffer.compare(cliA1200Wav, cliOffWav) !== 0 &&
      Buffer.compare(cliA500Wav, cliA1200Wav) !== 0;

    const openmptMatchedFourWay = checkFourWay(
      'play-as openmpt',
      cliOpenmptWav,
      webOpenmptWav,
      playerOpenmpt.portWav,
      playerOpenmpt.exportWav,
      standinOpenmptPcm,
    );
    const openmptDistinctFromTracker =
      Buffer.compare(cliOpenmptWav, cliTrackerWav) !== 0 && cliOpenmptWav.byteLength !== cliTrackerWav.byteLength;

    return {
      a500MatchedFourWay,
      a1200MatchedFourWay,
      modFilterModesDistinctFromOffAndEachOther,
      openmptMatchedFourWay,
      openmptDistinctFromTracker,
      mismatches,
    };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}
