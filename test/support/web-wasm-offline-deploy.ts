import assert from 'node:assert/strict';
import { execFile, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { chromium } from 'playwright';
import { PRODUCT } from '../../web/src/lib/product.ts';
import { createShippedWasmHost } from '../../web/src/lib/wasm-host.ts';
import { inkOnStage, timeMoves, watchPolicy } from '../e2e/page.ts';
import { serve } from '../e2e/serve.ts';
import { withAstroBuildLock } from './astro-build-lock.ts';
import { showcaseModule } from './showcase-modules.ts';
import { assertWasmBuildFresh } from './wasm-host.ts';

const execFileAsync = promisify(execFile);

const BASE_PATH = '/LightTracker/';
const OFFLINE_PROBE_FILE = 'offline-probe.txt';
const EXPECTED_ENGINE_UNAVAILABLE = 'The audio engine could not be loaded.';
const EXPECTED_TRAP_TOAST = 'Playback stopped on an engine error. Choose another song or play again.';
const TRAP_PROBE_TITLE = 'LIGHTTRACKER_TRAP_PROBE';
const CORRUPT_FILE_SNIPPETS = [
  'not a module',
  'header is wrong',
  'ends early',
  'older than',
  'Choose another song',
] as const;

export interface RepoRootOptions {
  readonly repoRoot: string;
}

export interface OfflineWasmAndTruncatedResult {
  readonly swPrecachesEngineWasm: boolean;
  readonly wasmServedAsApplicationWasm: boolean;
  readonly offlineSongPlaysOnRustWasm: boolean;
  readonly truncatedWasmShowsEngineFailureWords: boolean;
  readonly truncatedWasmNotMisreportedAsCorruptFile: boolean;
}

export interface WorkletTrapRecoveryResult {
  readonly shippedWasmUnchangedWithoutTrapFeature: boolean;
  readonly trapOccurredMidSongInBrowser: boolean;
  readonly pageShowedTrapRecoveryWords: boolean;
  readonly nextSongPlayedCleanlyAfterTrap: boolean;
}

export interface DeployConfigAndCrateLicensesResult {
  readonly releaseProfileMatchesLocks: boolean;
  readonly shippedWasmCrateCount: number;
  readonly missingLicenseCrates: readonly string[];
  readonly dockerfilePinsRustAndWasmTools: boolean;
  readonly dockerignoreIncludesWasmBuildInputs: boolean;
  readonly pagesWorkflowPinsRustAndWasmTools: boolean;
}

interface PrecacheEntry {
  readonly url: string;
  readonly integrity: string;
}

interface TempBuiltSite {
  readonly outDir: string;
  readonly site: string;
  readonly base: string;
}

function sha256Bytes(bytes: Uint8Array): string {
  return createHash('sha256').update(bytes).digest('hex');
}

function sriSha256(bytes: Uint8Array): string {
  return `sha256-${createHash('sha256').update(bytes).digest('base64')}`;
}

function parseSwManifest(workerSource: string): {
  readonly version: string;
  readonly entries: readonly PrecacheEntry[];
} {
  const version = /^const VERSION = "([0-9a-f]{64})";$/m.exec(workerSource)?.[1];
  const rawList = /^const PRECACHE = (\[.*\]);$/m.exec(workerSource)?.[1];
  if (version === undefined || rawList === undefined) {
    throw new Error('built sw.js missing VERSION or PRECACHE declaration');
  }
  const parsed: unknown = JSON.parse(rawList);
  if (!Array.isArray(parsed)) {
    throw new Error('built sw.js PRECACHE is not an array');
  }
  const entries = parsed.map((item: unknown): PrecacheEntry => {
    if (
      typeof item !== 'object' ||
      item === null ||
      !('url' in item) ||
      typeof item.url !== 'string' ||
      !('integrity' in item) ||
      typeof item.integrity !== 'string'
    ) {
      throw new Error('built sw.js PRECACHE entry missing url or integrity');
    }
    return { url: item.url, integrity: item.integrity };
  });
  return { version, entries };
}

async function withFreshTempSite<T>(
  repoRoot: string,
  base: string,
  prefix: string,
  run: (built: TempBuiltSite) => Promise<T>,
): Promise<T> {
  assertWasmBuildFresh();
  const astroRoot = join(repoRoot, 'web/.astro');
  await mkdir(astroRoot, { recursive: true });
  const outDir = await mkdtemp(join(astroRoot, prefix));
  let closeServer: (() => Promise<void>) | undefined;
  try {
    const astroBin = join(repoRoot, 'node_modules/astro/bin/astro.mjs');
    const buildArgs =
      base === '/'
        ? [astroBin, 'build', '--root', join(repoRoot, 'web'), '--outDir', outDir]
        : [astroBin, 'build', '--root', join(repoRoot, 'web'), '--base', base, '--outDir', outDir];
    await withAstroBuildLock(repoRoot, async () => {
      await execFileAsync(process.execPath, buildArgs, {
        cwd: repoRoot,
        env: { ...process.env, ASTRO_TELEMETRY_DISABLED: '1', DO_NOT_TRACK: '1' },
        maxBuffer: 16 * 1024 * 1024,
      });
    });
    const { server, site } = await serve(outDir, base, 0);
    closeServer = () =>
      new Promise<void>((resolveClose, rejectClose) => {
        server.close((error) => {
          if (error !== undefined) rejectClose(error);
          else resolveClose();
        });
        server.closeAllConnections();
      });
    return await run({ outDir, site, base });
  } finally {
    try {
      if (closeServer !== undefined) await closeServer();
    } finally {
      await rm(outDir, { recursive: true, force: true });
    }
  }
}

function buildTrapProbeS3mBytes(): Uint8Array<ArrayBuffer> {
  // S3M header bytes 0..28 hold the NUL-padded song title.
  const owned = showcaseModule('showcase-mono.s3m');
  owned.fill(0, 0, 28);
  for (let i = 0; i < TRAP_PROBE_TITLE.length; i++) {
    owned[i] = TRAP_PROBE_TITLE.charCodeAt(i);
  }
  return owned;
}

function hasCachedCargoRegistry(repoRoot: string): boolean {
  const envCargoHome = process.env['CARGO_HOME'];
  const cargoHome =
    envCargoHome !== undefined && envCargoHome.length > 0
      ? resolve(repoRoot, envCargoHome)
      : join(homedir(), '.cargo');
  return existsSync(join(cargoHome, 'registry/cache')) && existsSync(join(cargoHome, 'registry/index'));
}

function stripHashComment(line: string): string {
  let inDouble = false;
  let inSingle = false;
  let escaped = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (inDouble && ch === '\\') {
      escaped = true;
      continue;
    }
    if (!inSingle && ch === '"') {
      inDouble = !inDouble;
      continue;
    }
    if (!inDouble && ch === "'") {
      inSingle = !inSingle;
      continue;
    }
    if (!inDouble && !inSingle && ch === '#') {
      return line.slice(0, i);
    }
  }
  return line;
}

function stripHashComments(text: string): string {
  return text
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => stripHashComment(line))
    .join('\n');
}

function readTomlSection(tomlText: string, header: string): ReadonlyMap<string, string> | undefined {
  const lines = tomlText.replaceAll('\r\n', '\n').split('\n');
  let inSection = false;
  const entries = new Map<string, string>();
  for (const line of lines) {
    const trimmed = stripHashComment(line).trim();
    if (trimmed.length === 0) continue;
    if (trimmed.startsWith('[')) {
      if (inSection) break;
      if (trimmed === header) inSection = true;
      continue;
    }
    if (!inSection) continue;
    const eq = trimmed.indexOf('=');
    if (eq > 0) {
      entries.set(trimmed.slice(0, eq).trim(), trimmed.slice(eq + 1).trim());
    }
  }
  return inSection ? entries : undefined;
}

function hasWordBoundedCrateName(licensesText: string, crateName: string): boolean {
  const escaped = crateName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`(?<![A-Za-z0-9_-])${escaped}(?![A-Za-z0-9_-])`).test(licensesText);
}

function parseCargoTreeFeatures(line: string): readonly string[] | undefined {
  const match = /\[([^\]]*)\](?:\s+\(\*\))?\s*$/.exec(line.trim());
  if (match === null) return undefined;
  const raw = (match[1] ?? '').trim();
  if (raw.length === 0) return [];
  return raw
    .split(',')
    .map((feature) => feature.trim())
    .filter((feature) => feature.length > 0);
}

function verifyWasmCrateDefaultFeaturesClean(repoRoot: string): boolean {
  const wasmCargoToml = readFileSync(join(repoRoot, 'crates/lighttracker-wasm/Cargo.toml'), 'utf8');
  const featuresSection = readTomlSection(wasmCargoToml, '[features]');
  const defaultValue = featuresSection?.get('default');
  if (defaultValue === undefined || defaultValue.replace(/\s+/g, '') !== '[]') {
    return false;
  }

  const defaultTreeRes = spawnSync(
    'cargo',
    [
      'tree',
      '--locked',
      ...(hasCachedCargoRegistry(repoRoot) ? ['--offline'] : []),
      '-p',
      'lighttracker-wasm',
      '-e',
      'normal',
      '--target',
      'all',
      '--prefix',
      'none',
      '-f',
      '{p} [{f}]',
    ],
    {
      cwd: repoRoot,
      encoding: 'utf8',
      maxBuffer: 16 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'pipe'],
    },
  );
  if (defaultTreeRes.error !== undefined) {
    throw new Error(`cargo tree (default features) failed to spawn: ${defaultTreeRes.error.message}`);
  }
  if (defaultTreeRes.status !== 0) {
    throw new Error(
      `cargo tree (default features) exited ${String(defaultTreeRes.status)}:\n${defaultTreeRes.stderr}`,
    );
  }

  const lines = defaultTreeRes.stdout
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);

  let sawWasmRoot = false;
  let sawEngineDep = false;
  for (const line of lines) {
    if (line.startsWith('lighttracker-wasm ')) {
      sawWasmRoot = true;
      const enabled = parseCargoTreeFeatures(line);
      if (enabled === undefined) return false;
      if (enabled.includes('test-trap')) return false;
      if (enabled.some((feature) => feature !== 'default')) return false;
    } else if (line.startsWith('lighttracker-engine ')) {
      sawEngineDep = true;
      const enabled = parseCargoTreeFeatures(line);
      if (enabled === undefined) return false;
      if (enabled.includes('test-api') || enabled.includes('std')) return false;
    }
  }
  return sawWasmRoot && sawEngineDep;
}


export async function verifyOfflineWasmPrecacheAndTruncatedFailure(
  options: RepoRootOptions,
): Promise<OfflineWasmAndTruncatedResult> {
  const { repoRoot } = options;
  const shippedWasmPath = join(repoRoot, 'target/wasm-shipped/lighttracker_wasm_bg.wasm');
  const showcaseUpload = {
    name: 'showcase-stereo.s3m',
    mimeType: 'application/octet-stream',
    buffer: Buffer.from(showcaseModule('showcase-stereo.s3m')),
  };

  return await withFreshTempSite(repoRoot, BASE_PATH, 'web-wasm-offline-', async ({ outDir, site }) => {
    const expectedWasmBytes = new Uint8Array(await readFile(shippedWasmPath));
    const expectedIntegrity = sriSha256(expectedWasmBytes);
    const swText = await readFile(join(outDir, 'sw.js'), 'utf8');
    const manifest = parseSwManifest(swText);
    const engineEntry = manifest.entries.find((entry) => /^_astro\/lighttracker_wasm_bg[.-].*\.wasm$/.test(entry.url));
    const swPrecachesEngineWasm = engineEntry !== undefined && engineEntry.integrity === expectedIntegrity;
    if (engineEntry === undefined) {
      return {
        swPrecachesEngineWasm: false,
        wasmServedAsApplicationWasm: false,
        offlineSongPlaysOnRustWasm: false,
        truncatedWasmShowsEngineFailureWords: false,
        truncatedWasmNotMisreportedAsCorruptFile: false,
      };
    }

    const onlineResponse = await fetch(new URL(engineEntry.url, site));
    const onlineContentType = onlineResponse.headers.get('content-type')?.split(';', 1)[0]?.trim().toLowerCase() ?? '';
    const onlineBytes = new Uint8Array(await onlineResponse.arrayBuffer());
    const wasmServedAsApplicationWasm =
      onlineResponse.status === 200 &&
      onlineContentType === 'application/wasm' &&
      Buffer.compare(onlineBytes, expectedWasmBytes) === 0;

    const browser = await chromium.launch();
    try {
      const offlineProblems: string[] = [];
      const offlineCtx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
      await offlineCtx.addInitScript(watchPolicy);
      await offlineCtx.addInitScript(() => {
        let rustWasmWorkletCount = 0;
        Object.assign(globalThis, {
          __offlineWasmState: {
            getRustWasmWorkletCount: () => rustWasmWorkletCount,
          },
        });
        globalThis.AudioWorkletNode = new Proxy(globalThis.AudioWorkletNode, {
          construct(target, args, newTarget) {
            const rawOptions: unknown = args[2];
            if (typeof rawOptions === 'object' && rawOptions !== null && 'processorOptions' in rawOptions) {
              const procOpts: unknown = Reflect.get(rawOptions, 'processorOptions');
              if (typeof procOpts === 'object' && procOpts !== null && 'engineModule' in procOpts) {
                const mod: unknown = Reflect.get(procOpts, 'engineModule');
                if (mod instanceof WebAssembly.Module) {
                  const imports = WebAssembly.Module.imports(mod);
                  const exportNames = new Set(WebAssembly.Module.exports(mod).map((e) => e.name));
                  if (
                    imports.length === 0 &&
                    exportNames.has('lt_song_open') &&
                    exportNames.has('lt_engine_render')
                  ) {
                    rustWasmWorkletCount += 1;
                  }
                }
              }
            }
            return Reflect.construct(target, args, newTarget) as object;
          },
        });
      });
      const offlinePage = await offlineCtx.newPage();
      offlinePage.on('console', (message) => {
        const isProbe =
          message.location().url.endsWith(OFFLINE_PROBE_FILE) || message.text().includes(OFFLINE_PROBE_FILE);
        if (!isProbe && (message.type() === 'error' || message.type() === 'warning')) {
          offlineProblems.push(`${message.type()}: ${message.text()}`);
        }
      });
      offlinePage.on('pageerror', (error) => {
        offlineProblems.push(`pageerror: ${error.message}`);
      });

      await offlinePage.goto(site);
      await offlinePage.waitForFunction(() => navigator.serviceWorker.controller !== null, undefined, {
        timeout: 15_000,
      });
      const expectedCacheName = `${PRODUCT.name} ${BASE_PATH} ${manifest.version}`;
      const cachedPaths = await offlinePage.evaluate(
        async (name) =>
          (await (await caches.open(name)).keys()).map((req) => new URL(req.url).pathname).toSorted(),
        expectedCacheName,
      );
      const cachedHasEngineWasm = cachedPaths.includes(`${BASE_PATH}${engineEntry.url}`);

      await offlineCtx.setOffline(true);
      const probeResult = await offlinePage.evaluate(
        async (url) => fetch(url).then(() => 'answered', () => 'failed'),
        `${site}${OFFLINE_PROBE_FILE}`,
      );
      assert.equal(probeResult, 'failed', 'premise: browser context is genuinely offline');

      await offlinePage.reload();
      await offlinePage.locator('#welcome').waitFor({ state: 'visible', timeout: 15_000 });
      const offlineWasmFetch = await offlinePage.evaluate(async (url) => {
        const res = await fetch(url);
        return {
          status: res.status,
          contentType: res.headers.get('content-type')?.split(';', 1)[0]?.trim().toLowerCase() ?? '',
          byteLength: (await res.arrayBuffer()).byteLength,
        };
      }, `${site}${engineEntry.url}`);

      await offlinePage.setInputFiles('#files-input', showcaseUpload);
      await offlinePage.locator('#song-title', { hasText: /Showcase Stereo/i }).waitFor({ timeout: 15_000 });
      await offlinePage.click('#play-button');
      await offlinePage.locator('#play-button[aria-label="Pause"]').waitFor({ timeout: 15_000 });
      await timeMoves(offlinePage, 2);
      const stageInk = await inkOnStage(offlinePage);
      const offlineRustWasmWorkletCount = await offlinePage.evaluate(() => {
        const state = (
          globalThis as typeof globalThis & {
            __offlineWasmState?: { getRustWasmWorkletCount: () => number };
          }
        ).__offlineWasmState;
        if (state === undefined) throw new Error('missing offline wasm state');
        return state.getRustWasmWorkletCount();
      });

      const offlineSongPlaysOnRustWasm =
        cachedHasEngineWasm &&
        offlineWasmFetch.status === 200 &&
        offlineWasmFetch.contentType === 'application/wasm' &&
        offlineWasmFetch.byteLength === expectedWasmBytes.byteLength &&
        offlineRustWasmWorkletCount >= 1 &&
        stageInk > 0.02 &&
        offlineProblems.length === 0;
      await offlineCtx.close();

      const truncProblems: string[] = [];
      const truncCtx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
      await truncCtx.addInitScript(watchPolicy);
      const truncatedBytes = Buffer.from(expectedWasmBytes.subarray(0, 64));
      let truncatedRouteHits = 0;
      await truncCtx.route('**/lighttracker_wasm*.wasm', async (route) => {
        truncatedRouteHits += 1;
        await route.fulfill({
          status: 200,
          contentType: 'application/wasm',
          body: truncatedBytes,
        });
      });

      const truncPage = await truncCtx.newPage();
      truncPage.on('console', (message) => {
        if (message.type() === 'error' && message.text().includes('CSP violation:')) {
          truncProblems.push(`console error: ${message.text()}`);
        }
      });
      truncPage.on('pageerror', (error) => {
        truncProblems.push(`pageerror: ${error.message}`);
      });
      await truncPage.goto(site);
      const hitsBeforeSongLoad = truncatedRouteHits;
      await truncPage.setInputFiles('#files-input', showcaseUpload);

      await truncPage
        .locator('#song-detail', { hasText: EXPECTED_ENGINE_UNAVAILABLE })
        .waitFor({ state: 'visible', timeout: 15_000 });
      const detailText = (await truncPage.locator('#song-detail').textContent()) ?? '';
      const welcomeText = (await truncPage.locator('#welcome-text').textContent()) ?? '';
      const combinedText = `${detailText}\n${welcomeText}`;

      const truncatedWasmShowsEngineFailureWords =
        truncatedRouteHits > hitsBeforeSongLoad &&
        detailText.includes(EXPECTED_ENGINE_UNAVAILABLE) &&
        welcomeText.includes(EXPECTED_ENGINE_UNAVAILABLE) &&
        truncProblems.length === 0;
      const truncatedWasmNotMisreportedAsCorruptFile = CORRUPT_FILE_SNIPPETS.every(
        (snippet) => !combinedText.toLowerCase().includes(snippet.toLowerCase()),
      );
      await truncCtx.close();

      return {
        swPrecachesEngineWasm,
        wasmServedAsApplicationWasm,
        offlineSongPlaysOnRustWasm,
        truncatedWasmShowsEngineFailureWords,
        truncatedWasmNotMisreportedAsCorruptFile,
      };
    } finally {
      await browser.close();
    }
  });
}


export async function verifyWorkletTrapRecoveryInBrowser(
  options: RepoRootOptions,
): Promise<WorkletTrapRecoveryResult> {
  const { repoRoot } = options;
  assertWasmBuildFresh();

  const shippedWasmPath = join(repoRoot, 'target/wasm-shipped/lighttracker_wasm_bg.wasm');
  const trapWasmPath = join(repoRoot, 'target/wasm-trap-test/lighttracker_wasm_bg.wasm');
  const showcaseUpload = {
    name: 'showcase-stereo.s3m',
    mimeType: 'application/octet-stream',
    buffer: Buffer.from(showcaseModule('showcase-stereo.s3m')),
  };

  const shippedBeforeBytes = new Uint8Array(readFileSync(shippedWasmPath));
  const shippedBeforeSha = sha256Bytes(shippedBeforeBytes);

  const buildArgs = [
    'scripts/build-wasm-trap-test.ts',
    ...(hasCachedCargoRegistry(repoRoot) ? ['--offline'] : []),
  ];
  const buildRes = spawnSync(process.execPath, buildArgs, {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (buildRes.error !== undefined) {
    throw new Error(`failed to run scripts/build-wasm-trap-test.ts: ${buildRes.error.message}`);
  }
  if (buildRes.status !== 0) {
    throw new Error(
      `scripts/build-wasm-trap-test.ts exited ${String(buildRes.status)}:\n${buildRes.stdout}\n${buildRes.stderr}`,
    );
  }

  const shippedAfterBytes = new Uint8Array(readFileSync(shippedWasmPath));
  const trapBytes = new Uint8Array(readFileSync(trapWasmPath));
  const shippedAfterSha = sha256Bytes(shippedAfterBytes);
  const trapSha = sha256Bytes(trapBytes);
  const probeBytes = buildTrapProbeS3mBytes();

  let shippedBlocksRendered = 0;
  {
    const shippedHost = createShippedWasmHost(new WebAssembly.Module(shippedAfterBytes), { cacheRenderViews: true });
    const opened = shippedHost.openSong(probeBytes);
    assert.ok(opened.ok, 'premise: probe S3M opens on shipped module');
    let eng: ReturnType<typeof opened.value.engine> | undefined;
    try {
      eng = opened.value.engine({ sampleRate: 48_000, mode: 'pass' });
      const left = new Float32Array(128);
      const right = new Float32Array(128);
      for (let b = 0; b < 8; b++) {
        eng.render(left, right, 128, 0);
        shippedBlocksRendered += 1;
      }
    } finally {
      eng?.free();
      opened.value.free();
    }
    assert.equal(shippedHost.liveSessions(), 0);
  }

  let trapFiresOnBlock4InNode = false;
  {
    const trapHost = createShippedWasmHost(new WebAssembly.Module(trapBytes), { cacheRenderViews: true });
    const opened = trapHost.openSong(probeBytes);
    assert.ok(opened.ok, 'premise: probe S3M opens on trap-test module');
    let eng: ReturnType<typeof opened.value.engine> | undefined;
    let blocksRendered = 0;
    try {
      eng = opened.value.engine({ sampleRate: 48_000, mode: 'pass' });
      const left = new Float32Array(128);
      const right = new Float32Array(128);
      for (let b = 0; b < 8; b++) {
        eng.render(left, right, 128, 0);
        blocksRendered += 1;
      }
    } catch (error: unknown) {
      if (error instanceof WebAssembly.RuntimeError && blocksRendered === 3) {
        trapFiresOnBlock4InNode = true;
      } else {
        throw error;
      }
    } finally {
      eng?.free();
      opened.value.free();
    }
    assert.equal(trapHost.liveSessions(), 0);
    assert.equal(trapHost.liveInstances(), 0);
  }

  const defaultFeaturesClean = verifyWasmCrateDefaultFeaturesClean(repoRoot);
  const shippedWasmUnchangedWithoutTrapFeature =
    defaultFeaturesClean &&
    shippedBeforeSha === shippedAfterSha &&
    trapSha !== shippedAfterSha &&
    shippedBlocksRendered === 8 &&
    trapFiresOnBlock4InNode;

  return await withFreshTempSite(repoRoot, '/', 'web-wasm-trap-', async ({ site }) => {
    const browser = await chromium.launch();
    try {
      const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
      await context.addInitScript(watchPolicy);
      await context.addInitScript(() => {
        const events: { kind: string; id?: number }[] = [];
        let audioContextConstructs = 0;
        let workletNodeConstructs = 0;
        Object.assign(globalThis, {
          __trapProbeState: {
            events,
            getCounts: () => ({ audioContextConstructs, workletNodeConstructs }),
          },
        });
        globalThis.AudioContext = new Proxy(globalThis.AudioContext, {
          construct(target, args, newTarget) {
            audioContextConstructs += 1;
            return Reflect.construct(target, args, newTarget) as object;
          },
        });
        globalThis.AudioWorkletNode = new Proxy(globalThis.AudioWorkletNode, {
          construct(target, args, newTarget) {
            workletNodeConstructs += 1;
            return Reflect.construct(target, args, newTarget) as object;
          },
        });
        const desc = Object.getOwnPropertyDescriptor(MessagePort.prototype, 'onmessage');
        const rawSet: unknown = desc === undefined ? undefined : Reflect.get(desc, 'set');
        const rawGet: unknown = desc === undefined ? undefined : Reflect.get(desc, 'get');
        if (typeof rawSet === 'function' && typeof rawGet === 'function') {
          Object.defineProperty(MessagePort.prototype, 'onmessage', {
            configurable: true,
            get(this: MessagePort): unknown {
              return Reflect.apply(rawGet, this, []) as unknown;
            },
            set(this: MessagePort, handler: ((this: MessagePort, ev: MessageEvent) => unknown) | null) {
              if (typeof handler !== 'function') {
                Reflect.apply(rawSet, this, [handler]);
                return;
              }
              Reflect.apply(rawSet, this, [
                function wrapped(this: MessagePort, ev: MessageEvent): unknown {
                  const data: unknown = ev.data;
                  if (typeof data === 'object' && data !== null && 'kind' in data) {
                    const kind = String(data.kind);
                    if ('id' in data) {
                      events.push({ kind, id: Number(data.id) });
                    } else {
                      events.push({ kind });
                    }
                  }
                  return handler.call(this, ev);
                },
              ]);
            },
          });
        }
      });

      await context.route('**/lighttracker_wasm*.wasm', async (route) => {
        await route.fulfill({
          status: 200,
          contentType: 'application/wasm',
          body: Buffer.from(trapBytes),
        });
      });

      const problems: string[] = [];
      const page = await context.newPage();
      page.on('console', (message) => {
        if (message.type() === 'error' || message.type() === 'warning') {
          problems.push(`${message.type()}: ${message.text()}`);
        }
      });
      page.on('pageerror', (error) => {
        problems.push(`pageerror: ${error.message}`);
      });

      await page.goto(site);
      await page.setInputFiles('#files-input', {
        name: 'trap-probe.s3m',
        mimeType: 'application/octet-stream',
        buffer: Buffer.from(probeBytes),
      });
      await page.locator('#song-title', { hasText: TRAP_PROBE_TITLE }).waitFor({ timeout: 15_000 });
      await page.click('#play-button');
      await page
        .locator('#toast-text', { hasText: EXPECTED_TRAP_TOAST })
        .waitFor({ state: 'visible', timeout: 15_000 });
      const toastText = (await page.locator('#toast-text').textContent()) ?? '';
      await page.locator('#play-button[aria-label="Play"]').waitFor({ timeout: 5_000 });

      const afterTrap = await page.evaluate(() => {
        const state = (
          globalThis as typeof globalThis & {
            __trapProbeState?: {
              events: { kind: string; id?: number }[];
              getCounts: () => { audioContextConstructs: number; workletNodeConstructs: number };
            };
          }
        ).__trapProbeState;
        if (state === undefined) throw new Error('missing trap probe state');
        return { events: [...state.events], counts: state.getCounts() };
      });

      const loadedIdx = afterTrap.events.findIndex((ev) => ev.kind === 'loaded' && ev.id === 1);
      const trappedIdx = afterTrap.events.findIndex((ev) => ev.kind === 'trapped' && ev.id === 1);
      const trapOccurredMidSongInBrowser =
        loadedIdx >= 0 &&
        trappedIdx > loadedIdx &&
        afterTrap.counts.audioContextConstructs === 1 &&
        afterTrap.counts.workletNodeConstructs === 1;
      const pageShowedTrapRecoveryWords = toastText.includes(EXPECTED_TRAP_TOAST);

      await page.setInputFiles('#files-input', showcaseUpload);
      await page.locator('#playlist-items li .title', { hasText: /Showcase Stereo/i }).click();
      await page.locator('#song-title', { hasText: /Showcase Stereo/i }).waitFor({ timeout: 15_000 });
      await page.locator('#play-button[aria-label="Pause"]').waitFor({ timeout: 15_000 });
      await timeMoves(page, 2);

      const afterNextSong = await page.evaluate(() => {
        const state = (
          globalThis as typeof globalThis & {
            __trapProbeState?: {
              events: { kind: string; id?: number }[];
              getCounts: () => { audioContextConstructs: number; workletNodeConstructs: number };
            };
          }
        ).__trapProbeState;
        if (state === undefined) throw new Error('missing trap probe state');
        return {
          hasNextSongViews: state.events.some((ev) => ev.kind === 'view' && ev.id === 2),
          counts: state.getCounts(),
        };
      });

      const nextSongPlayedCleanlyAfterTrap =
        afterNextSong.hasNextSongViews &&
        afterNextSong.counts.audioContextConstructs === 1 &&
        afterNextSong.counts.workletNodeConstructs === 2 &&
        problems.length === 0;

      await context.close();
      return {
        shippedWasmUnchangedWithoutTrapFeature,
        trapOccurredMidSongInBrowser,
        pageShowedTrapRecoveryWords,
        nextSongPlayedCleanlyAfterTrap,
      };
    } finally {
      await browser.close();
    }
  });
}

export function verifyDeployConfigAndCrateLicenses(
  options: RepoRootOptions,
): DeployConfigAndCrateLicensesResult {
  const { repoRoot } = options;

  const cargoToml = readFileSync(join(repoRoot, 'Cargo.toml'), 'utf8');
  const release = readTomlSection(cargoToml, '[profile.release]');
  const defaultFeaturesClean = verifyWasmCrateDefaultFeaturesClean(repoRoot);
  const releaseProfileMatchesLocks =
    release !== undefined &&
    release.get('opt-level') === '"s"' &&
    release.get('lto') === 'true' &&
    release.get('codegen-units') === '1' &&
    release.get('panic') === '"abort"' &&
    release.get('overflow-checks') === 'true' &&
    defaultFeaturesClean;

  const treeRes = spawnSync(
    'cargo',
    [
      'tree',
      '--locked',
      ...(hasCachedCargoRegistry(repoRoot) ? ['--offline'] : []),
      '-p',
      'lighttracker-wasm',
      '-e',
      'normal',
      '--target',
      'all',
      '--no-default-features',
      '--prefix',
      'none',
    ],
    {
      cwd: repoRoot,
      encoding: 'utf8',
      maxBuffer: 16 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'pipe'],
    },
  );
  if (treeRes.error !== undefined) {
    throw new Error(`cargo tree failed to spawn: ${treeRes.error.message}`);
  }
  if (treeRes.status !== 0) {
    throw new Error(`cargo tree exited ${String(treeRes.status)}:\n${treeRes.stderr}`);
  }

  const crateNames = [
    ...new Set(
      treeRes.stdout
        .replaceAll('\r\n', '\n')
        .split('\n')
        .map((line) => (line.trim().split(/\s+/)[0] ?? '').trim())
        .filter((name) => name.length > 0),
    ),
  ].sort();

  const licensesText = readFileSync(join(repoRoot, 'web/public/licenses.txt'), 'utf8');
  const missingLicenseCrates = crateNames.filter((name) => !hasWordBoundedCrateName(licensesText, name));

  const dockerfile = stripHashComments(readFileSync(join(repoRoot, 'Dockerfile'), 'utf8'));
  const dockerNpmCiIdx = dockerfile.search(/^\s*RUN\s+npm ci\s*$/m);
  const dockerNpmBuildIdx = dockerfile.search(/^\s*RUN\s+npm run build\s*$/m);
  const dockerfilePinsRustAndWasmTools =
    /^\s*FROM\s+node:22\.23\.4-bookworm-slim(?=\s|$)/m.test(dockerfile) &&
    /^\s*FROM\s+rust:1\.97\.0-slim-bookworm(?=\s|$)/m.test(dockerfile) &&
    /^\s*ARG\s+WASM_BINDGEN_VERSION=0\.2\.130\s*$/m.test(dockerfile) &&
    /^\s*ARG\s+BINARYEN_VERSION=132\s*$/m.test(dockerfile) &&
    /^\s*ENV\s+RUSTUP_TOOLCHAIN=1\.97\.0\s*$/m.test(dockerfile) &&
    /rustup\s+target\s+add\s+wasm32-unknown-unknown(?=\s|$)/.test(dockerfile) &&
    /cargo\s+install\s+--locked\s+wasm-bindgen-cli\s+--version\s+(?:"\$\{WASM_BINDGEN_VERSION\}"|\$\{WASM_BINDGEN_VERSION\})(?=\s|$)/.test(
      dockerfile,
    ) &&
    /github\.com\/WebAssembly\/binaryen\/releases\/download\/version_\$\{BINARYEN_VERSION\}\/binaryen-version_\$\{BINARYEN_VERSION\}-/.test(
      dockerfile,
    ) &&
    /wasm-opt\s+--version(?=\s|$)/.test(dockerfile) &&
    dockerNpmCiIdx >= 0 &&
    dockerNpmBuildIdx > dockerNpmCiIdx &&
    /^\s*FROM\s+nginx:1\.30-alpine(?=\s|$)/m.test(dockerfile);

  const dockerignoreLines = readFileSync(join(repoRoot, '.dockerignore'), 'utf8')
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith('#'));
  const dockerignoreSet = new Set(dockerignoreLines);
  const scriptsStarIdx = dockerignoreLines.indexOf('scripts/*');
  const unignoreShippedIdx = dockerignoreLines.indexOf('!scripts/build-wasm-shipped.ts');
  const dockerignoreIncludesWasmBuildInputs =
    !dockerignoreSet.has('crates') &&
    !dockerignoreSet.has('crates/') &&
    !dockerignoreSet.has('Cargo.toml') &&
    !dockerignoreSet.has('Cargo.lock') &&
    !dockerignoreSet.has('rust-toolchain.toml') &&
    !dockerignoreSet.has('scripts') &&
    !dockerignoreSet.has('scripts/') &&
    scriptsStarIdx >= 0 &&
    unignoreShippedIdx > scriptsStarIdx;

  const pagesYml = stripHashComments(readFileSync(join(repoRoot, '.github/workflows/pages.yml'), 'utf8'));
  const pagesInstallIdx = pagesYml.search(
    /rustup\s+toolchain\s+install\s+(?:"\$\{RUST_VERSION\}"|\$\{RUST_VERSION\})\s(?:[^\n#;&|]*\s)?--target\s+wasm32-unknown-unknown(?=\s|$)/,
  );
  const pagesBindgenIdx = pagesYml.search(
    /cargo\s+install\s+--locked\s(?:[^\n#;&|]*\s)?wasm-bindgen-cli\s+--version\s+(?:"\$\{WASM_BINDGEN_VERSION\}"|\$\{WASM_BINDGEN_VERSION\})(?=\s|$)/,
  );
  const pagesBinaryenIdx = pagesYml.search(
    /github\.com\/WebAssembly\/binaryen\/releases\/download\/version_\$\{BINARYEN_VERSION\}\/binaryen-version_\$\{BINARYEN_VERSION\}-/,
  );
  const pagesBuildIdx = pagesYml.search(/npm run build -- --base(?=\s|$)/);
  const pagesWorkflowPinsRustAndWasmTools =
    /^\s*node-version:\s*(?:'22\.23\.4'|"22\.23\.4"|22\.23\.4)\s*$/m.test(pagesYml) &&
    /^\s*RUST_VERSION:\s*(?:'1\.97\.0'|"1\.97\.0"|1\.97\.0)\s*$/m.test(pagesYml) &&
    /^\s*RUSTUP_TOOLCHAIN:\s*(?:'1\.97\.0'|"1\.97\.0"|1\.97\.0)\s*$/m.test(pagesYml) &&
    /^\s*WASM_BINDGEN_VERSION:\s*(?:'0\.2\.130'|"0\.2\.130"|0\.2\.130)\s*$/m.test(pagesYml) &&
    /^\s*BINARYEN_VERSION:\s*(?:'132'|"132"|132)\s*$/m.test(pagesYml) &&
    /wasm-opt\s+--version(?=\s|$)/.test(pagesYml) &&
    pagesInstallIdx >= 0 &&
    pagesBindgenIdx >= 0 &&
    pagesBinaryenIdx >= 0 &&
    pagesBuildIdx > pagesInstallIdx &&
    pagesBuildIdx > pagesBindgenIdx &&
    pagesBuildIdx > pagesBinaryenIdx;

  return {
    releaseProfileMatchesLocks,
    shippedWasmCrateCount: crateNames.length,
    missingLicenseCrates,
    dockerfilePinsRustAndWasmTools,
    dockerignoreIncludesWasmBuildInputs,
    pagesWorkflowPinsRustAndWasmTools,
  };
}
