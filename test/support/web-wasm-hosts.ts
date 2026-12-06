import assert from 'node:assert/strict';
import { execFile, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { chromium, type Page } from 'playwright';
import { failureWords, separationNote } from '../../web/src/lib/app/words.ts';
import {
  PROCESSOR_NAME,
  STEREO_SEPARATION,
  type FromEngine,
  type ToEngine,
} from '../../web/src/lib/engine/protocol.ts';
import type { FileBytes, StreamEncoder } from '../../web/src/lib/export/encoder.ts';
import { EXPORT_BLOCK_FRAMES, renderSong } from '../../web/src/lib/export/render.ts';
import { showcaseModule } from './showcase-modules.ts';
import {
  createShippedWasmHost,
  shippedHostLiveInstances,
  shippedHostLiveSessions,
  shippedHostMemoryBytes,
} from '../../web/src/lib/wasm-host.ts';
import { openModuleFile } from '../../web/src/scripts/module-file.ts';
import { inkOnStage, timeMoves, watchPolicy } from '../e2e/page.ts';
import { serve } from '../e2e/serve.ts';
import { withAstroBuildLock } from './astro-build-lock.ts';
import { CORPUS, specialFixtureBytes } from './corpus.ts';
import { DEFAULT_LISTENING } from './export.ts';
import { assertWasmBuildFresh, getShippedHost, loadShippedWasmModuleSync } from './wasm-host.ts';

const execFileAsync = promisify(execFile);

const SAMPLE_RATE = 48_000;
const QUANTUM_FRAMES = 128;
const WASM_PAGE_BYTES = 65_536;
const LARGE_SONG_MIN_BYTES = 20 * 1024 * 1024;
const GROWTH_BIG_FRAMES = 262_144;

const STRICT_CSP_POLICY: Readonly<Record<string, RegExp>> = {
  'default-src': /^'self'$/,
  'connect-src': /^'self'$/,
  'img-src': /^'self' data: blob:$/,
  'media-src': /^'self' blob:$/,
  'font-src': /^'self'$/,
  'worker-src': /^'self'$/,
  'object-src': /^'none'$/,
  'base-uri': /^'self'$/,
  'form-action': /^'none'$/,
  'script-src': /^'self' 'wasm-unsafe-eval'( 'sha256-[A-Za-z0-9+/=]+')+$/,
  'style-src': /^'self'( 'sha256-[A-Za-z0-9+/=]+')+$/,
};

const ALLOWED_WASM_COMPILE_FILES: ReadonlySet<string> = new Set([
  'web/src/lib/wasm-host.ts',
  'web/src/lib/export/vorbis.ts',
  'web/src/lib/export/wasm-encoder.ts',
  'web/src/scripts/wasm-compile.ts',
  'web/src/scripts/export.worker.ts',
]);

const WASM_COMPILE_PATTERN =
  /WebAssembly\.(compile|compileStreaming|instantiate|instantiateStreaming|validate)|new WebAssembly\.(Module|Instance)/;

export interface RepoRootOptions {
  readonly repoRoot: string;
}

export interface StaleViewGrowthResult {
  readonly uncheckedStaleViewFailedAsExpected: boolean;
  readonly checkedViewMatchedAfterGrowth: boolean;
  readonly chunkInvarianceMatched: boolean;
  readonly liveSessionsAfterSuite: number;
}

export interface MemoryReclamationOptions {
  readonly repoRoot: string;
  readonly sequentialSongCount: number;
}

export interface MemoryReclamationResult {
  readonly inspectorLargeThenSmallWithinOnePage: boolean;
  readonly exportLargeThenSmallWithinOnePage: boolean;
  readonly workletLargeThenSmallWithinOnePage: boolean;
  readonly inspector300SongsWithinOnePage: boolean;
  readonly export300SongsWithinOnePage: boolean;
  readonly worklet300SongsWithinOnePage: boolean;
  readonly liveSessionsAfterAll: number;
}

export interface MainThreadWasmAndCspResult {
  readonly disallowedWasmCompileSites: readonly string[];
  readonly mainThreadWasmCallsRecorded: readonly string[];
  readonly cspPolicyUnchanged: boolean;
  readonly workletBrokenModuleShowsWords: boolean;
}

export interface BrowserOfflineAndStereo60Result {
  readonly corpusTotal: number;
  readonly corpusOfflineRendered: number;
  readonly corpusOfflineMismatches: readonly string[];
  readonly stereo60TwoSongsMatched: boolean;
  readonly stereo60SecondSongFromFrameZero: boolean;
  readonly exportAt60Matches100AndCliByteExact: boolean;
  readonly exportDialogShows100PercentNotice: boolean;
}

interface RawShippedWasmExports {
  readonly memory: WebAssembly.Memory;
  lt_input_buf_ptr(len: number): number;
  lt_song_open(len: number): number;
  lt_engine_new(song: number, rate: number, mode: number): number;
  lt_engine_render(engine: number, frames: number, mono: number): number;
  lt_engine_render_left_ptr(engine: number): number;
  lt_engine_render_right_ptr(engine: number): number;
  lt_engine_free(engine: number): number;
  lt_song_free(song: number): number;
}

class FakeWorkletPort {
  onmessage: ((event: { readonly data: ToEngine }) => void) | null = null;
  readonly posted: FromEngine[] = [];
  postMessage(message: FromEngine): void {
    this.posted.push(message);
  }
}

interface WorkletProcessorInitOptions {
  readonly processorOptions?: {
    readonly engineModule?: unknown;
    readonly reportReady?: unknown;
  };
}

interface WorkletProcessorInstance {
  readonly port: FakeWorkletPort;
  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean;
}

type WorkletProcessorCtor = new (options?: WorkletProcessorInitOptions) => WorkletProcessorInstance;

let cachedWorkletCtor: WorkletProcessorCtor | undefined;

async function loadWorkletProcessorCtor(): Promise<WorkletProcessorCtor> {
  if (cachedWorkletCtor !== undefined) return cachedWorkletCtor;
  let registered: WorkletProcessorCtor | undefined;
  Reflect.set(globalThis, 'sampleRate', SAMPLE_RATE);
  Reflect.set(
    globalThis,
    'AudioWorkletProcessor',
    class {
      readonly port = new FakeWorkletPort();
    },
  );
  Reflect.set(globalThis, 'registerProcessor', (name: string, ctor: WorkletProcessorCtor) => {
    assert.equal(name, PROCESSOR_NAME);
    registered = ctor;
  });
  await import('../../web/src/scripts/worklet.ts');
  if (registered === undefined) {
    throw new Error('src/scripts/worklet.ts did not register a processor');
  }
  cachedWorkletCtor = registered;
  return registered;
}

function sendWorklet(proc: WorkletProcessorInstance, message: ToEngine): void {
  const handler = proc.port.onmessage;
  if (handler === null) throw new Error('worklet processor port has no onmessage handler');
  handler({ data: message });
}

function ownedBytes(src: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(new ArrayBuffer(src.byteLength));
  out.set(src);
  return out;
}

function createCountingEncoder(): StreamEncoder {
  let framesWritten = 0;
  return {
    write(left: Float32Array): FileBytes {
      framesWritten += left.length;
      return new Uint8Array(0);
    },
    finish(): { readonly head: FileBytes; readonly tail: FileBytes } {
      const out = new Uint8Array(4);
      new DataView(out.buffer).setUint32(0, framesWritten >>> 0, true);
      return { head: out, tail: new Uint8Array(0) };
    },
    free(): void {},
  };
}

function compareDeepExact(a: unknown, b: unknown, path: string): string | undefined {
  if (Object.is(a, b)) return undefined;
  if (typeof a !== typeof b || a === null || b === null) {
    return `${path}: a=${String(a)} vs b=${String(b)}`;
  }
  if (typeof a === 'object' && Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) {
    return `${path}: prototype mismatch`;
  }
  if (a instanceof Float32Array && b instanceof Float32Array) {
    if (a.length !== b.length) return `${path}.length: a=${a.length} vs b=${b.length}`;
    const ab = new Uint32Array(a.buffer, a.byteOffset, a.length);
    const bb = new Uint32Array(b.buffer, b.byteOffset, b.length);
    for (let i = 0; i < a.length; i++) {
      if (ab[i] !== bb[i]) {
        return `${path}[${i}]: a=${String(a[i])} (0x${(ab[i] ?? 0).toString(16)}) vs b=${String(b[i])} (0x${(bb[i] ?? 0).toString(16)})`;
      }
    }
    return undefined;
  }
  if (a instanceof Float64Array && b instanceof Float64Array) {
    if (a.length !== b.length) return `${path}.length: a=${a.length} vs b=${b.length}`;
    const ab = new Uint32Array(a.buffer, a.byteOffset, a.length * 2);
    const bb = new Uint32Array(b.buffer, b.byteOffset, b.length * 2);
    for (let i = 0; i < ab.length; i++) {
      if (ab[i] !== bb[i]) {
        const idx = i >>> 1;
        return `${path}[${idx}]: a=${String(a[idx])} vs b=${String(b[idx])}`;
      }
    }
    return undefined;
  }
  if (a instanceof Uint8Array && b instanceof Uint8Array) {
    if (a.length !== b.length) return `${path}.length: a=${a.length} vs b=${b.length}`;
    for (let i = 0; i < a.length; i++) {
      if (a[i] !== b[i]) return `${path}[${i}]: a=${String(a[i])} vs b=${String(b[i])}`;
    }
    return undefined;
  }
  if (a instanceof Uint16Array && b instanceof Uint16Array) {
    if (a.length !== b.length) return `${path}.length: a=${a.length} vs b=${b.length}`;
    for (let i = 0; i < a.length; i++) {
      if (a[i] !== b[i]) return `${path}[${i}]: a=${String(a[i])} vs b=${String(b[i])}`;
    }
    return undefined;
  }
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return `${path}.length: a=${a.length} vs b=${b.length}`;
    for (let i = 0; i < a.length; i++) {
      const diff = compareDeepExact(a[i], b[i], `${path}[${i}]`);
      if (diff !== undefined) return diff;
    }
    return undefined;
  }
  if (typeof a === 'object' && typeof b === 'object') {
    const aRec = a as Record<string, unknown>;
    const bRec = b as Record<string, unknown>;
    const keys = new Set([...Object.keys(aRec), ...Object.keys(bRec)]);
    for (const key of keys) {
      if (Object.hasOwn(aRec, key) !== Object.hasOwn(bRec, key)) {
        return `${path}.${key}: own-property presence mismatch`;
      }
      const diff = compareDeepExact(aRec[key], bRec[key], `${path}.${key}`);
      if (diff !== undefined) return diff;
    }
    return undefined;
  }
  return `${path}: a=${JSON.stringify(a)} vs b=${JSON.stringify(b)}`;
}

interface TempBuiltSite {
  readonly outDir: string;
  readonly site: string;
  readonly workletFileName: string;
  readonly compilerWorkerFileName: string;
}

async function withFreshTempSite<T>(
  repoRoot: string,
  run: (built: TempBuiltSite) => Promise<T>,
): Promise<T> {
  assertWasmBuildFresh();
  const astroRoot = join(repoRoot, 'web/.astro');
  await mkdir(astroRoot, { recursive: true });
  const outDir = await mkdtemp(join(astroRoot, 'web-wasm-hosts-'));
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
    const workletFileName = assetFiles.find((name) => /^worklet[.-].*\.js$/.test(name));
    const compilerWorkerFileName = assetFiles.find((name) => /^wasm-compiler\.worker[.-].*\.js$/.test(name));
    if (workletFileName === undefined) {
      throw new Error(`built temp site missing worklet asset in ${assetsDir}`);
    }
    if (compilerWorkerFileName === undefined) {
      throw new Error(`built temp site missing wasm-compiler.worker asset in ${assetsDir}`);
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
    return await run({ outDir, site, workletFileName, compilerWorkerFileName });
  } finally {
    try {
      if (closeServer !== undefined) await closeServer();
    } finally {
      await rm(outDir, { recursive: true, force: true });
    }
  }
}

async function captureDownloadBytes(page: Page, trigger: () => Promise<void>): Promise<Uint8Array> {
  const [download] = await Promise.all([page.waitForEvent('download'), trigger()]);
  const filePath = await download.path();
  return new Uint8Array(await readFile(filePath));
}

function hashNodeRenderRust(
  bytes: Uint8Array,
  sampleRate: number,
  stereoPercent: number,
): {
  readonly frames: number;
  readonly leftSha256: string;
  readonly rightSha256: string;
  readonly first128LeftBits: readonly number[];
  readonly first128RightBits: readonly number[];
  readonly nonZeroSamples: number;
} {
  const opened = getShippedHost().openSong(bytes);
  if (!opened.ok) {
    throw new Error(`rust openSong refused corpus entry: ${JSON.stringify(opened.error)}`);
  }
  const song = opened.value;
  try {
    const pass = song.measure(sampleRate);
    const frames = pass.frames;
    const engine = song.engine({ sampleRate, mode: 'pass' });
    try {
      engine.setStereoSeparation(stereoPercent);
      const leftHash = createHash('sha256');
      const rightHash = createHash('sha256');
      const block = 8_192;
      const left = new Float32Array(block);
      const right = new Float32Array(block);
      let first128LeftBits: readonly number[] = [];
      let first128RightBits: readonly number[] = [];
      let nonZeroSamples = 0;
      let done = 0;
      while (done < frames) {
        const count = Math.min(block, frames - done);
        engine.render(left, right, count, 0);
        if (done === 0) {
          const headLen = Math.min(QUANTUM_FRAMES, count);
          first128LeftBits = Array.from(new Uint32Array(left.buffer, 0, headLen));
          first128RightBits = Array.from(new Uint32Array(right.buffer, 0, headLen));
        }
        for (let i = 0; i < count; i++) {
          if ((left[i] ?? 0) !== 0 || (right[i] ?? 0) !== 0) nonZeroSamples += 1;
        }
        leftHash.update(new Uint8Array(left.buffer, 0, count * 4));
        rightHash.update(new Uint8Array(right.buffer, 0, count * 4));
        done += count;
      }
      return {
        frames,
        leftSha256: leftHash.digest('hex'),
        rightSha256: rightHash.digest('hex'),
        first128LeftBits,
        first128RightBits,
        nonZeroSamples,
      };
    } finally {
      engine.free();
    }
  } finally {
    song.free();
  }
}

function renderCliWavBytes(repoRoot: string, scratchDir: string, songBytes: Uint8Array, fileName: string): Uint8Array {
  const inputPath = join(scratchDir, fileName);
  const outputPath = join(scratchDir, 'cli-out.wav');
  writeFileSync(inputPath, songBytes);
  const verifyBin = join(repoRoot, 'target/verify-bins/lighttracker');
  const debugBin = join(repoRoot, 'target/debug/lighttracker');
  const binPath = existsSync(verifyBin) ? verifyBin : existsSync(debugBin) ? debugBin : undefined;
  const res =
    binPath !== undefined
      ? spawnSync(binPath, ['render', inputPath, '--output', outputPath], {
          cwd: repoRoot,
          encoding: 'utf8',
          maxBuffer: 16 * 1024 * 1024,
        })
      : spawnSync('cargo', ['run', '--locked', '--quiet', '-p', 'lighttracker-cli', '--', 'render', inputPath, '--output', outputPath], {
          cwd: repoRoot,
          encoding: 'utf8',
          maxBuffer: 16 * 1024 * 1024,
        });
  if (res.error !== undefined) throw res.error;
  if (res.status !== 0) {
    throw new Error(`lighttracker render failed (${String(res.status)}):\n${res.stdout}\n${res.stderr}`);
  }
  return new Uint8Array(readFileSync(outputPath));
}


export function verifyStaleViewGrowthAndLiveSessions(options: RepoRootOptions): StaleViewGrowthResult {
  void options.repoRoot;
  assertWasmBuildFresh();
  const mod = loadShippedWasmModuleSync();
  const stereoBytes = showcaseModule('showcase-stereo.s3m');

  let uncheckedStaleViewFailedAsExpected: boolean;
  {
    const inst = new WebAssembly.Instance(mod, {});
    const ex = inst.exports as unknown as RawShippedWasmExports;
    const inPtr = ex.lt_input_buf_ptr(stereoBytes.byteLength) >>> 0;
    new Uint8Array(ex.memory.buffer, inPtr, stereoBytes.byteLength).set(stereoBytes);
    const songId = ex.lt_song_open(stereoBytes.byteLength) >>> 0;
    const engId = ex.lt_engine_new(songId, SAMPLE_RATE, 1) >>> 0;
    try {
      assert.equal(ex.lt_engine_render(engId, QUANTUM_FRAMES, 0) >>> 0, QUANTUM_FRAMES);
      const initialBuf = ex.memory.buffer;
      const initialBytes = initialBuf.byteLength;
      const uncheckedCachedView = new Float32Array(initialBuf);
      assert.equal(ex.lt_engine_render(engId, GROWTH_BIG_FRAMES, 0) >>> 0, GROWTH_BIG_FRAMES);
      const grownBuf = ex.memory.buffer;
      const leftIdx = (ex.lt_engine_render_left_ptr(engId) >>> 0) >>> 2;
      const refreshedView = new Float32Array(grownBuf);

      let actualNonZero = 0;
      let staleNonZero = 0;
      for (let i = 0; i < GROWTH_BIG_FRAMES; i++) {
        if ((refreshedView[leftIdx + i] ?? 0) !== 0) actualNonZero += 1;
        if ((uncheckedCachedView[leftIdx + i] ?? 0) !== 0) staleNonZero += 1;
      }
      uncheckedStaleViewFailedAsExpected =
        grownBuf !== initialBuf &&
        grownBuf.byteLength > initialBytes &&
        uncheckedCachedView.length === 0 &&
        uncheckedCachedView[leftIdx] === undefined &&
        staleNonZero === 0 &&
        actualNonZero > 0;
    } finally {
      ex.lt_engine_free(engId);
      ex.lt_song_free(songId);
    }
  }

  const checkedHost = createShippedWasmHost(mod, { cacheRenderViews: true });
  const freshHost = createShippedWasmHost(mod, { cacheRenderViews: false });
  let checkedViewMatchedAfterGrowth: boolean;
  let chunkInvarianceMatched: boolean;

  const cSong = checkedHost.openSong(stereoBytes);
  const fSong = freshHost.openSong(stereoBytes);
  assert.ok(cSong.ok && fSong.ok);
  try {
    const cEng = cSong.value.engine({ sampleRate: SAMPLE_RATE, mode: 'loop' });
    const fEng = fSong.value.engine({ sampleRate: SAMPLE_RATE, mode: 'loop' });
    try {
      const totalFrames = QUANTUM_FRAMES + GROWTH_BIG_FRAMES;
      const cL = new Float32Array(totalFrames);
      const cR = new Float32Array(totalFrames);
      const fL = new Float32Array(totalFrames);
      const fR = new Float32Array(totalFrames);

      cEng.render(cL, cR, QUANTUM_FRAMES, 0);
      fEng.render(fL, fR, QUANTUM_FRAMES, 0);
      const beforeGrowthBytes = checkedHost.memoryBytes();
      assert.equal(compareDeepExact(cEng.view(), fEng.view(), 'preGrowthView'), undefined);
      cEng.render(cL, cR, GROWTH_BIG_FRAMES, QUANTUM_FRAMES);
      fEng.render(fL, fR, GROWTH_BIG_FRAMES, QUANTUM_FRAMES);
      assert.ok(checkedHost.memoryBytes() > beforeGrowthBytes, 'premise: checkedHost linear memory grew');

      const cBitsL = new Uint32Array(cL.buffer);
      const fBitsL = new Uint32Array(fL.buffer);
      const cBitsR = new Uint32Array(cR.buffer);
      const fBitsR = new Uint32Array(fR.buffer);
      let growthDiffs = 0;
      for (let i = 0; i < totalFrames; i++) {
        if (cBitsL[i] !== fBitsL[i] || cBitsR[i] !== fBitsR[i]) {
          growthDiffs += 1;
          break;
        }
      }
      checkedViewMatchedAfterGrowth =
        growthDiffs === 0 && compareDeepExact(cEng.view(), fEng.view(), 'growthView') === undefined;

      const chunkEng = cSong.value.engine({ sampleRate: SAMPLE_RATE, mode: 'loop' });
      try {
        const vL = new Float32Array(totalFrames);
        const vR = new Float32Array(totalFrames);
        const cuts = [128, 37, 255, 1024, 4096, 17, 16384, 65536, 99999] as const;
        let offset = 0;
        let cutIndex = 0;
        while (offset < totalFrames) {
          const step = Math.min(cuts[cutIndex % cuts.length] ?? 128, totalFrames - offset);
          chunkEng.render(vL, vR, step, offset);
          offset += step;
          cutIndex += 1;
        }
        const vBitsL = new Uint32Array(vL.buffer);
        const vBitsR = new Uint32Array(vR.buffer);
        let chunkDiffs = 0;
        for (let i = 0; i < totalFrames; i++) {
          if (cBitsL[i] !== vBitsL[i] || cBitsR[i] !== vBitsR[i]) {
            chunkDiffs += 1;
            break;
          }
        }
        chunkInvarianceMatched =
          chunkDiffs === 0 && compareDeepExact(cEng.view(), chunkEng.view(), 'chunkView') === undefined;
      } finally {
        chunkEng.free();
      }
    } finally {
      cEng.free();
      fEng.free();
    }
    assert.equal(checkedHost.liveSessions(), 1, 'checkedHost must have 1 live song session after engine free');
    assert.equal(freshHost.liveSessions(), 1, 'freshHost must have 1 live song session after engine free');
  } finally {
    cSong.value.free();
    fSong.value.free();
  }

  return {
    uncheckedStaleViewFailedAsExpected,
    checkedViewMatchedAfterGrowth,
    chunkInvarianceMatched,
    liveSessionsAfterSuite: checkedHost.liveSessions() + freshHost.liveSessions() + shippedHostLiveSessions(),
  };
}


export async function verifyPerSongMemoryReclamationAcrossHosts(
  options: MemoryReclamationOptions,
): Promise<MemoryReclamationResult> {
  const { sequentialSongCount } = options;
  assertWasmBuildFresh();
  const mod = loadShippedWasmModuleSync();
  const smallBytes = ownedBytes(showcaseModule('showcase-stereo.s3m'));
  const largeBytes = specialFixtureBytes('large-20mb.xm');
  assert.ok(largeBytes.byteLength >= LARGE_SONG_MIN_BYTES, `expected >= 20 MB XM, got ${largeBytes.byteLength}`);
  const smallBlob = new Blob([smallBytes]);
  const largeBlob = new Blob([largeBytes]);

  const shortCorpusBytes: Uint8Array<ArrayBuffer>[] = [];
  for (const entry of CORPUS) {
    if (entry.kind === 'crafted') {
      shortCorpusBytes.push(ownedBytes(entry.bytes()));
    }
    if (shortCorpusBytes.length >= 24) break;
  }
  assert.ok(shortCorpusBytes.length >= 8, 'expected crafted corpus songs for sequential memory test');

  const inspectorHost = createShippedWasmHost(mod, { cacheRenderViews: false });
  const inspectOne = async (blob: Blob, measureLiveMem: boolean): Promise<number> => {
    const opened = await openModuleFile(blob, inspectorHost, 'tracker');
    assert.ok(opened.ok, 'inspector openModuleFile failed');
    const song = opened.value;
    try {
      song.facts();
      song.measure(SAMPLE_RATE);
      song.words();
      return measureLiveMem ? inspectorHost.memoryBytes() : 0;
    } finally {
      song.free();
    }
  };
  const inspectorSmallBaseline = await inspectOne(smallBlob, true);
  assert.equal(inspectorHost.memoryBytes(), 0);
  const inspectorLargePeak = await inspectOne(largeBlob, true);
  assert.ok(inspectorLargePeak >= LARGE_SONG_MIN_BYTES, `inspector 20 MB premise: got ${inspectorLargePeak}`);
  assert.equal(inspectorHost.memoryBytes(), 0);
  const inspectorAfterLarge = await inspectOne(smallBlob, true);
  const inspectorLargeThenSmallWithinOnePage = Math.abs(inspectorAfterLarge - inspectorSmallBaseline) <= WASM_PAGE_BYTES;

  for (let i = 0; i < sequentialSongCount; i++) {
    const item = shortCorpusBytes[i % shortCorpusBytes.length];
    if (item !== undefined) await inspectOne(new Blob([item]), false);
  }
  const inspectorAfter300 = await inspectOne(smallBlob, true);
  const inspector300SongsWithinOnePage =
    Math.abs(inspectorAfter300 - inspectorSmallBaseline) <= WASM_PAGE_BYTES &&
    inspectorHost.liveInstances() === 0 &&
    inspectorHost.memoryBytes() === 0;

  const exportHost = createShippedWasmHost(mod, { cacheRenderViews: false });
  const exportOne = async (blob: Blob, measureLiveMem: boolean): Promise<number> => {
    const opened = await openModuleFile(blob, exportHost, 'tracker');
    assert.ok(opened.ok, 'export openModuleFile failed');
    const song = opened.value;
    const encoder = createCountingEncoder();
    try {
      song.facts();
      renderSong(song, SAMPLE_RATE, EXPORT_BLOCK_FRAMES, encoder, () => {}, DEFAULT_LISTENING);
      return measureLiveMem ? exportHost.memoryBytes() : 0;
    } finally {
      try {
        encoder.free();
      } finally {
        song.free();
      }
    }
  };
  const exportSmallBaseline = await exportOne(smallBlob, true);
  assert.equal(exportHost.memoryBytes(), 0);
  const exportLargePeak = await exportOne(largeBlob, true);
  assert.ok(exportLargePeak >= LARGE_SONG_MIN_BYTES, `export 20 MB premise: got ${exportLargePeak}`);
  assert.equal(exportHost.memoryBytes(), 0);
  const exportAfterLarge = await exportOne(smallBlob, true);
  const exportLargeThenSmallWithinOnePage = Math.abs(exportAfterLarge - exportSmallBaseline) <= WASM_PAGE_BYTES;

  for (let i = 0; i < sequentialSongCount; i++) {
    const item = shortCorpusBytes[i % shortCorpusBytes.length];
    if (item !== undefined) await exportOne(new Blob([item]), false);
  }
  const exportAfter300 = await exportOne(smallBlob, true);
  const export300SongsWithinOnePage =
    Math.abs(exportAfter300 - exportSmallBaseline) <= WASM_PAGE_BYTES &&
    exportHost.liveInstances() === 0 &&
    exportHost.memoryBytes() === 0;

  const WorkletCtor = await loadWorkletProcessorCtor();
  const proc = new WorkletCtor({ processorOptions: { engineModule: mod } });
  const left = new Float32Array(QUANTUM_FRAMES);
  const right = new Float32Array(QUANTUM_FRAMES);
  let loadId = 1;
  const loadAndRenderWorklet = (bytes: Uint8Array<ArrayBuffer>): number => {
    const id = loadId++;
    sendWorklet(proc, { kind: 'load', id, bytes: bytes.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
    const reply = proc.port.posted.at(-1);
    assert.ok(reply !== undefined && reply.kind === 'loaded' && reply.id === id, `worklet failed to load id=${id}`);
    sendWorklet(proc, { kind: 'play' });
    proc.process([], [[left, right]]);
    proc.process([], [[left, right]]);
    return shippedHostMemoryBytes();
  };

  let workletLargeThenSmallWithinOnePage: boolean;
  let worklet300SongsWithinOnePage: boolean;
  try {
    const workletSmallBaseline = loadAndRenderWorklet(smallBytes);
    assert.equal(shippedHostLiveInstances(), 1);
    const workletLargePeak = loadAndRenderWorklet(largeBytes);
    assert.ok(workletLargePeak >= LARGE_SONG_MIN_BYTES, `worklet 20 MB premise: got ${workletLargePeak}`);
    assert.equal(shippedHostLiveInstances(), 1);
    const workletAfterLarge = loadAndRenderWorklet(smallBytes);
    assert.equal(shippedHostLiveInstances(), 1);
    workletLargeThenSmallWithinOnePage = Math.abs(workletAfterLarge - workletSmallBaseline) <= WASM_PAGE_BYTES;

    for (let i = 0; i < sequentialSongCount; i++) {
      const item = shortCorpusBytes[i % shortCorpusBytes.length];
      if (item !== undefined) loadAndRenderWorklet(item);
    }
    const workletAfter300 = loadAndRenderWorklet(smallBytes);
    assert.equal(shippedHostLiveInstances(), 1);
    worklet300SongsWithinOnePage = Math.abs(workletAfter300 - workletSmallBaseline) <= WASM_PAGE_BYTES;
  } finally {
    sendWorklet(proc, { kind: 'unload' });
  }

  return {
    inspectorLargeThenSmallWithinOnePage,
    exportLargeThenSmallWithinOnePage,
    workletLargeThenSmallWithinOnePage,
    inspector300SongsWithinOnePage,
    export300SongsWithinOnePage,
    worklet300SongsWithinOnePage,
    liveSessionsAfterAll:
      inspectorHost.liveSessions() + exportHost.liveSessions() + shippedHostLiveSessions(),
  };
}


export async function verifyMainThreadZeroWasmAndCspCensus(
  options: RepoRootOptions,
): Promise<MainThreadWasmAndCspResult> {
  const { repoRoot } = options;

  const srcRoot = join(repoRoot, 'web/src');
  const disallowedWasmCompileSites: string[] = [];
  for (const rel of readdirSync(srcRoot, { recursive: true, encoding: 'utf8' })) {
    const posixRel = `web/src/${rel.replaceAll('\\', '/')}`;
    const absPath = join(repoRoot, posixRel);
    if (!statSync(absPath).isFile() || posixRel.endsWith('.test.ts')) continue;
    const text = readFileSync(absPath, 'utf8');
    if (!WASM_COMPILE_PATTERN.test(text)) continue;
    if (!ALLOWED_WASM_COMPILE_FILES.has(posixRel)) {
      disallowedWasmCompileSites.push(posixRel);
    }
  }
  disallowedWasmCompileSites.sort();

  return await withFreshTempSite(repoRoot, async ({ outDir, site, workletFileName }) => {
    const showcaseUpload = {
      name: 'showcase-stereo.s3m',
      mimeType: 'application/octet-stream',
      buffer: Buffer.from(showcaseModule('showcase-stereo.s3m')),
    };
    const browser = await chromium.launch();
    try {
      const cspViolations: string[] = [];
      const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, acceptDownloads: true });
      await context.addInitScript(watchPolicy);
      await context.addInitScript(() => {
        const calls: string[] = [];
        Object.assign(globalThis, { __mainThreadWasmCalls: calls });
        const origWasm = globalThis.WebAssembly;
        const wrapMethod = (name: 'compile' | 'compileStreaming' | 'instantiate' | 'instantiateStreaming' | 'validate'): void => {
          const orig = Reflect.get(origWasm, name) as unknown;
          if (typeof orig !== 'function') return;
          Reflect.set(origWasm, name, function wrapped(this: unknown, ...args: unknown[]): unknown {
            calls.push(`WebAssembly.${name}`);
            return Reflect.apply(orig, this, args) as unknown;
          });
        };
        wrapMethod('compile');
        wrapMethod('compileStreaming');
        wrapMethod('instantiate');
        wrapMethod('instantiateStreaming');
        wrapMethod('validate');
        const OrigModule = origWasm.Module;
        Reflect.set(
          origWasm,
          'Module',
          new Proxy(OrigModule, {
            construct(target, argArray, newTarget) {
              calls.push('new WebAssembly.Module');
              return Reflect.construct(target, argArray, newTarget) as object;
            },
          }),
        );
        const OrigInstance = origWasm.Instance;
        Reflect.set(
          origWasm,
          'Instance',
          new Proxy(OrigInstance, {
            construct(target, argArray, newTarget) {
              calls.push('new WebAssembly.Instance');
              return Reflect.construct(target, argArray, newTarget) as object;
            },
          }),
        );
      });

      const page = await context.newPage();
      page.on('console', (msg) => {
        if (msg.text().startsWith('CSP violation:')) cspViolations.push(msg.text());
      });
      await page.goto(site);

      const policies = await page.locator('meta[http-equiv="content-security-policy"]').evaluateAll((metas) =>
        metas.map((meta) => meta.getAttribute('content') ?? ''),
      );
      let cspPolicyUnchanged = policies.length === 1;
      if (cspPolicyUnchanged) {
        const entries = (policies[0] ?? '')
          .split(';')
          .map((part) => part.trim())
          .filter((part) => part !== '')
          .map((part) => {
            const [name = '', ...sources] = part.split(/\s+/);
            return [name, sources.join(' ')] as const;
          });
        const directives = new Map(entries);
        const keysMatch =
          directives.size === entries.length &&
          [...directives.keys()].toSorted().join(',') === Object.keys(STRICT_CSP_POLICY).toSorted().join(',');
        if (!keysMatch) {
          cspPolicyUnchanged = false;
        } else {
          for (const [name, allowed] of Object.entries(STRICT_CSP_POLICY)) {
            if (!allowed.test(directives.get(name) ?? '')) {
              cspPolicyUnchanged = false;
              break;
            }
          }
        }
      }

      await page.setInputFiles('#files-input', showcaseUpload);
      await page.locator('#song-title', { hasText: /Showcase Stereo/i }).waitFor();
      await page.click('#play-button');
      await page.locator('#play-button[aria-label="Pause"]').waitFor();
      await page.waitForFunction(() => document.getElementById('telemetry-row')?.textContent !== undefined);
      await timeMoves(page, 1);
      assert.ok((await inkOnStage(page)) > 0.01, 'premise: stage drew playing song');

      const wavBytes = await captureDownloadBytes(page, async () => {
        await page.click('#export-button');
        await page.locator('#export-dialog[open][data-step="choosing"]').waitFor();
        await page.click('#export-choice-wav');
      });
      assert.equal(Buffer.from(wavBytes.subarray(0, 4)).toString('ascii'), 'RIFF', 'premise: export produced WAV');

      const mainThreadWasmCallsRecorded = await page.evaluate(() => {
        const calls = (globalThis as typeof globalThis & { __mainThreadWasmCalls?: unknown }).__mainThreadWasmCalls;
        if (!Array.isArray(calls)) throw new Error('main-thread WebAssembly trap init script was not installed');
        return calls.map(String);
      });
      if (cspViolations.length > 0) cspPolicyUnchanged = false;
      await context.close();

      writeFileSync(
        join(outDir, '_astro', workletFileName),
        'throw new Error("simulated broken worklet module");\n',
        'utf8',
      );
      const brokenCtx = await browser.newContext({ viewport: { width: 1280, height: 800 }, serviceWorkers: 'block' });
      const brokenPage = await brokenCtx.newPage();
      await brokenPage.goto(site);
      await brokenPage.setInputFiles('#files-input', showcaseUpload);
      await brokenPage.locator('#song-title', { hasText: /Showcase Stereo/i }).waitFor();
      await brokenPage.click('#play-button');
      const expectedSilentWords = failureWords({ kind: 'silent', error: { kind: 'workletFailed', reason: '' } });
      await brokenPage.locator('#toast-text', { hasText: expectedSilentWords }).waitFor({ state: 'visible', timeout: 10_000 });
      await brokenPage.locator('#play-button[disabled]').waitFor({ timeout: 5_000 });
      const shownWords = (await brokenPage.locator('#toast-text').textContent()) ?? '';
      const workletBrokenModuleShowsWords = shownWords.includes(expectedSilentWords);
      await brokenCtx.close();

      return {
        disallowedWasmCompileSites,
        mainThreadWasmCallsRecorded,
        cspPolicyUnchanged,
        workletBrokenModuleShowsWords,
      };
    } finally {
      await browser.close();
    }
  });
}


export async function verifyBrowserOfflineRenderAndStereo60Parity(
  options: RepoRootOptions,
): Promise<BrowserOfflineAndStereo60Result> {
  const { repoRoot } = options;

  const corpusExpectations = CORPUS.map((entry) => {
    const bytes = ownedBytes(entry.bytes());
    const at100 = hashNodeRenderRust(bytes, SAMPLE_RATE, STEREO_SEPARATION.neutral);
    return { entry, bytes, at100 };
  });

  const stereoDiffering: {
    readonly index: number;
    readonly id: string;
    readonly fileName: string;
    readonly bytes: Uint8Array<ArrayBuffer>;
    readonly at100: ReturnType<typeof hashNodeRenderRust>;
    readonly at60: ReturnType<typeof hashNodeRenderRust>;
  }[] = [];

  for (let i = 0; i < corpusExpectations.length && stereoDiffering.length < 2; i++) {
    const item = corpusExpectations[i];
    if (item === undefined) continue;
    const at60 = hashNodeRenderRust(item.bytes, SAMPLE_RATE, 60);
    if (
      (at60.leftSha256 !== item.at100.leftSha256 || at60.rightSha256 !== item.at100.rightSha256) &&
      (at60.first128LeftBits.join(',') !== item.at100.first128LeftBits.join(',') ||
        at60.first128RightBits.join(',') !== item.at100.first128RightBits.join(','))
    ) {
      stereoDiffering.push({
        index: i,
        id: item.entry.id,
        fileName: item.entry.fileName,
        bytes: item.bytes,
        at100: item.at100,
        at60,
      });
    }
  }
  assert.equal(stereoDiffering.length, 2, 'premise: found two corpus songs whose sides differ at 60% vs 100% from frame 0');
  const firstStereo = stereoDiffering[0];
  const secondStereo = stereoDiffering[1];
  if (firstStereo === undefined || secondStereo === undefined) {
    throw new Error('missing stereo-differing corpus songs');
  }

  return await withFreshTempSite(repoRoot, async ({ outDir, site, workletFileName, compilerWorkerFileName }) => {
    const workletAssetUrl = `/_astro/${workletFileName}`;
    const compilerAssetUrl = `/_astro/${compilerWorkerFileName}`;
    const browser = await chromium.launch();
    try {
      // Recycle BrowserContext every 24 offline contexts so Chromium tears down AudioWorklet threads / WASM cages.
      const OFFLINE_BATCH_SIZE = 24;
      const openOfflineBatch = async () => {
        const batchCtx = await browser.newContext({ viewport: { width: 1280, height: 800 }, serviceWorkers: 'block' });
        await batchCtx.route('**/__corpus/*', (route) => {
          const url = new URL(route.request().url());
          const idx = Number.parseInt(url.pathname.slice(url.pathname.lastIndexOf('/') + 1), 10);
          const item = corpusExpectations[idx];
          if (item === undefined) {
            return route.fulfill({ status: 404, body: 'not found' });
          }
          return route.fulfill({
            status: 200,
            contentType: 'application/octet-stream',
            body: Buffer.from(item.bytes),
          });
        });

        const batchPage = await batchCtx.newPage();
        await batchPage.goto(site);

        await batchPage.evaluate(async (compilerUrl: string) => {
          const compiled = await new Promise<WebAssembly.Module>((resolve, reject) => {
            const worker = new Worker(compilerUrl, { type: 'module' });
            worker.onmessage = (event: MessageEvent<{ readonly ok: boolean; readonly module?: WebAssembly.Module; readonly reason?: string }>) => {
              worker.terminate();
              if (event.data.ok && event.data.module instanceof WebAssembly.Module) {
                resolve(event.data.module);
              } else {
                reject(new Error(`compiler worker failed: ${String(event.data.reason)}`));
              }
            };
            worker.onerror = (event) => {
              worker.terminate();
              reject(new Error(event.message || 'compiler worker error'));
            };
            worker.postMessage('compile');
          });
          Object.assign(globalThis, { __compiledEngineModule: compiled });
        }, compilerAssetUrl);
        return { batchCtx, batchPage };
      };

      const corpusOfflineMismatches: string[] = [];
      let corpusOfflineRendered = 0;

      interface OfflineRenderHash {
        readonly leftSha256: string;
        readonly rightSha256: string;
        readonly first128LeftBits: readonly number[];
        readonly first128RightBits: readonly number[];
      }

      const renderInOfflineWorklet = async (
        targetPage: Page,
        loadSequence: readonly number[],
        frames: number,
        stereoPercent: number,
        sendStereoOnlyOnce: boolean,
      ): Promise<OfflineRenderHash> =>
        await targetPage.evaluate(
          async (args: {
            readonly workletUrl: string;
            readonly procName: string;
            readonly loadSequence: readonly number[];
            readonly frames: number;
            readonly sampleRate: number;
            readonly stereoPercent: number;
            readonly sendStereoOnlyOnce: boolean;
          }): Promise<OfflineRenderHash> => {
            const mod = (globalThis as typeof globalThis & { __compiledEngineModule?: WebAssembly.Module })
              .__compiledEngineModule;
            if (!(mod instanceof WebAssembly.Module)) throw new Error('missing compiled engine module');

            const buffers: ArrayBuffer[] = [];
            for (const idx of args.loadSequence) {
              const resp = await fetch(`/__corpus/${idx}`);
              if (!resp.ok) throw new Error(`failed to fetch /__corpus/${idx}`);
              buffers.push(await resp.arrayBuffer());
            }

            const ctx = new OfflineAudioContext(2, args.frames, args.sampleRate);
            await ctx.audioWorklet.addModule(args.workletUrl);
            const node = new AudioWorkletNode(ctx, args.procName, {
              numberOfInputs: 0,
              numberOfOutputs: 1,
              outputChannelCount: [2],
              processorOptions: { engineModule: mod, reportReady: true },
            });
            node.connect(ctx.destination);

            const waitForKind = (expectedKind: string, expectedId?: number): Promise<void> =>
              new Promise<void>((resolve, reject) => {
                const timer = setTimeout(() => {
                  reject(
                    new Error(
                      `OfflineAudioContext worklet timed out waiting for ${expectedKind} (id=${String(expectedId)}, frames=${String(args.frames)}, seq=${JSON.stringify(args.loadSequence)})`,
                    ),
                  );
                }, 20_000);
                node.onprocessorerror = () => {
                  clearTimeout(timer);
                  reject(new Error('OfflineAudioContext AudioWorkletNode processor error'));
                };
                node.port.onmessage = (event: MessageEvent<{ readonly kind: string; readonly id?: number }>) => {
                  const msg = event.data;
                  if (msg.kind === 'refused' || msg.kind === 'trapped') {
                    clearTimeout(timer);
                    reject(new Error(`worklet reported ${msg.kind}`));
                    return;
                  }
                  if (msg.kind === expectedKind && (expectedId === undefined || msg.id === expectedId)) {
                    clearTimeout(timer);
                    resolve();
                  }
                };
              });

            const readyWait = waitForKind('ready');
            await readyWait;

            node.port.postMessage({ kind: 'stereoSeparation', percent: args.stereoPercent });
            for (let step = 0; step < buffers.length; step++) {
              const raw = buffers[step];
              if (raw === undefined) continue;
              const id = step + 1;
              if (!args.sendStereoOnlyOnce && step > 0) {
                node.port.postMessage({ kind: 'stereoSeparation', percent: args.stereoPercent });
              }
              const loadedWait = waitForKind('loaded', id);
              const bytes = new Uint8Array(raw);
              node.port.postMessage({ kind: 'load', id, bytes, mode: 'pass', song: 0, playAs: 'tracker' }, [bytes.buffer]);
              await loadedWait;
            }
            const lastId = buffers.length;
            const syncedWait = waitForKind('view', lastId);
            node.port.postMessage({ kind: 'play' });
            node.port.postMessage({ kind: 'seekTime', seconds: 0 });
            await syncedWait;

            const rendered = await ctx.startRendering();
            node.port.postMessage({ kind: 'unload' });
            node.port.onmessage = null;
            node.onprocessorerror = null;
            node.disconnect();
            const left = rendered.getChannelData(0);
            const right = rendered.getChannelData(1);

            const toHex = (digest: ArrayBuffer): string =>
              Array.from(new Uint8Array(digest))
                .map((b) => b.toString(16).padStart(2, '0'))
                .join('');
            const leftView = new Uint8Array(left.buffer, left.byteOffset, left.byteLength);
            const rightView = new Uint8Array(right.buffer, right.byteOffset, right.byteLength);
            const [leftDigest, rightDigest] = await Promise.all([
              crypto.subtle.digest('SHA-256', leftView),
              crypto.subtle.digest('SHA-256', rightView),
            ]);
            const headLen = Math.min(128, left.length);
            return {
              leftSha256: toHex(leftDigest),
              rightSha256: toHex(rightDigest),
              first128LeftBits: Array.from(new Uint32Array(left.buffer, left.byteOffset, headLen)),
              first128RightBits: Array.from(new Uint32Array(right.buffer, right.byteOffset, headLen)),
            };
          },
          {
            workletUrl: workletAssetUrl,
            procName: PROCESSOR_NAME,
            loadSequence,
            frames,
            sampleRate: SAMPLE_RATE,
            stereoPercent,
            sendStereoOnlyOnce,
          },
        );

      for (let start = 0; start < corpusExpectations.length; start += OFFLINE_BATCH_SIZE) {
        const end = Math.min(start + OFFLINE_BATCH_SIZE, corpusExpectations.length);
        const { batchCtx, batchPage } = await openOfflineBatch();
        try {
          for (let i = start; i < end; i++) {
            const item = corpusExpectations[i];
            if (item === undefined) continue;
            const actual = await renderInOfflineWorklet(batchPage, [i], item.at100.frames, STEREO_SEPARATION.neutral, true);
            corpusOfflineRendered += 1;
            if (actual.leftSha256 !== item.at100.leftSha256 || actual.rightSha256 !== item.at100.rightSha256) {
              corpusOfflineMismatches.push(
                `${item.entry.id}: L(${actual.leftSha256} vs ${item.at100.leftSha256}) R(${actual.rightSha256} vs ${item.at100.rightSha256})`,
              );
            }
          }
        } finally {
          await batchCtx.close();
        }
      }

      const stereoBatch = await openOfflineBatch();
      let offlineSong1At60: OfflineRenderHash;
      let offlineSong2At60AfterSong1: OfflineRenderHash;
      try {
        offlineSong1At60 = await renderInOfflineWorklet(
          stereoBatch.batchPage,
          [firstStereo.index],
          firstStereo.at60.frames,
          60,
          true,
        );
        offlineSong2At60AfterSong1 = await renderInOfflineWorklet(
          stereoBatch.batchPage,
          [firstStereo.index, secondStereo.index],
          secondStereo.at60.frames,
          60,
          true,
        );
      } finally {
        await stereoBatch.batchCtx.close();
      }

      const song1Matched60 =
        offlineSong1At60.leftSha256 === firstStereo.at60.leftSha256 &&
        offlineSong1At60.rightSha256 === firstStereo.at60.rightSha256 &&
        (offlineSong1At60.leftSha256 !== firstStereo.at100.leftSha256 ||
          offlineSong1At60.rightSha256 !== firstStereo.at100.rightSha256);

      const song2Matched60 =
        offlineSong2At60AfterSong1.leftSha256 === secondStereo.at60.leftSha256 &&
        offlineSong2At60AfterSong1.rightSha256 === secondStereo.at60.rightSha256 &&
        (offlineSong2At60AfterSong1.leftSha256 !== secondStereo.at100.leftSha256 ||
          offlineSong2At60AfterSong1.rightSha256 !== secondStereo.at100.rightSha256);

      const stereo60SecondSongFromFrameZero =
        offlineSong2At60AfterSong1.first128LeftBits.join(',') === secondStereo.at60.first128LeftBits.join(',') &&
        offlineSong2At60AfterSong1.first128RightBits.join(',') === secondStereo.at60.first128RightBits.join(',') &&
        (offlineSong2At60AfterSong1.first128LeftBits.join(',') !== secondStereo.at100.first128LeftBits.join(',') ||
          offlineSong2At60AfterSong1.first128RightBits.join(',') !== secondStereo.at100.first128RightBits.join(','));

      const uiCtx = await browser.newContext({ viewport: { width: 1280, height: 800 }, acceptDownloads: true });
      await uiCtx.addInitScript(watchPolicy);
      await uiCtx.addInitScript(() => {
        const posts: { readonly kind: string; readonly percent?: number; readonly id?: number }[] = [];
        Object.assign(globalThis, { __workletPosts: posts });
        const OrigNode = globalThis.AudioWorkletNode;
        const WrappedNode = new Proxy(OrigNode, {
          construct(target, argArray, newTarget) {
            const node = Reflect.construct(target, argArray, newTarget) as AudioWorkletNode;
            const origPost = node.port.postMessage.bind(node.port);
            node.port.postMessage = ((message: unknown, transfer?: Transferable[]) => {
              if (typeof message === 'object' && message !== null && 'kind' in message) {
                const rec = message as { readonly kind: string; readonly percent?: number; readonly id?: number };
                posts.push({
                  kind: rec.kind,
                  ...(rec.percent !== undefined ? { percent: rec.percent } : {}),
                  ...(rec.id !== undefined ? { id: rec.id } : {}),
                });
              }
              if (transfer !== undefined) origPost(message, transfer);
              else origPost(message);
            }) as MessagePort['postMessage'];
            return node;
          },
        });
        Reflect.set(globalThis, 'AudioWorkletNode', WrappedNode);
      });

      const uiPage = await uiCtx.newPage();
      await uiPage.goto(site);

      const slider = uiPage.getByRole('slider', { name: 'Stereo separation' });
      await slider.focus();
      await uiPage.keyboard.press('ArrowLeft');
      await uiPage.keyboard.press('ArrowLeft');
      await uiPage.locator('#separation[aria-valuetext="60%"]').waitFor({ state: 'attached' });
      await uiPage.locator('#separation-value', { hasText: /^60%$/ }).waitFor({ state: 'attached' });

      // 01-/02- prefixes pin planImport reading order.
      await uiPage.setInputFiles('#files-input', [
        { name: `01-${firstStereo.fileName}`, mimeType: 'application/octet-stream', buffer: Buffer.from(firstStereo.bytes) },
        { name: `02-${secondStereo.fileName}`, mimeType: 'application/octet-stream', buffer: Buffer.from(secondStereo.bytes) },
      ]);
      await uiPage.locator('#export-button:not([disabled])').waitFor();
      await uiPage.click('#play-button');
      await uiPage.locator('#play-button[aria-label="Pause"]').waitFor();
      await uiPage.click('#next-button');
      await uiPage.waitForFunction(() => {
        const posts = (globalThis as typeof globalThis & { __workletPosts?: { readonly kind: string }[] }).__workletPosts ?? [];
        return posts.filter((p) => p.kind === 'load').length >= 2;
      });
      const uiPosts = await uiPage.evaluate(
        () => [...((globalThis as typeof globalThis & { __workletPosts?: { readonly kind: string; readonly percent?: number }[] }).__workletPosts ?? [])],
      );
      const firstUiPost = uiPosts[0];
      const uiKept60AcrossBothSongs =
        firstUiPost?.kind === 'stereoSeparation' &&
        firstUiPost.percent === 60 &&
        uiPosts.filter((p) => p.kind === 'stereoSeparation').every((p) => p.percent === 60);

      // Repeat:one prevents a short song from auto-advancing between the 60% and 100% exports.
      await uiPage.click('#repeat-button');
      await uiPage.click('#repeat-button');
      await uiPage.locator('#repeat-button[data-repeat="one"]').waitFor();
      await uiPage.locator('#playlist-items li.row').nth(0).locator('.row-main').click();
      await uiPage.waitForFunction(
        () => document.querySelector('#playlist-items li.row')?.getAttribute('data-state') === 'current',
      );
      await uiPage.locator('#export-button:not([disabled])').waitFor();
      if (!(await uiPage.locator('#stop-button').isDisabled())) {
        await uiPage.click('#stop-button');
        await uiPage.locator('#stop-button[disabled]').waitFor();
      }

      await uiPage.click('#export-button');
      await uiPage.locator('#export-dialog[open][data-step="choosing"]').waitFor();
      const noticeVisible = await uiPage.locator('#export-separation').isVisible();
      const noticeText = (await uiPage.locator('#export-separation').textContent()) ?? '';
      const exportDialogShows100PercentNotice = noticeVisible && noticeText.trim() === separationNote(60);

      const wavAt60 = await captureDownloadBytes(uiPage, async () => {
        await uiPage.click('#export-choice-wav');
      });

      await uiPage.getByRole('button', { name: 'Reset stereo separation to 100%' }).click();
      await uiPage.locator('#separation[aria-valuetext="100%"]').waitFor({ state: 'attached' });
      const wavAt100 = await captureDownloadBytes(uiPage, async () => {
        await uiPage.click('#export-button');
        await uiPage.locator('#export-dialog[open][data-step="choosing"]').waitFor();
        await uiPage.click('#export-choice-wav');
      });
      await uiCtx.close();

      const cliWav = renderCliWavBytes(repoRoot, outDir, firstStereo.bytes, firstStereo.fileName);
      const exportAt60Matches100AndCliByteExact =
        wavAt60.byteLength > 44 &&
        Buffer.compare(wavAt60, wavAt100) === 0 &&
        Buffer.compare(wavAt60, cliWav) === 0;

      return {
        corpusTotal: corpusExpectations.length,
        corpusOfflineRendered,
        corpusOfflineMismatches,
        stereo60TwoSongsMatched: song1Matched60 && song2Matched60 && uiKept60AcrossBothSongs,
        stereo60SecondSongFromFrameZero,
        exportAt60Matches100AndCliByteExact,
        exportDialogShows100PercentNotice,
      };
    } finally {
      await browser.close();
    }
  });
}
