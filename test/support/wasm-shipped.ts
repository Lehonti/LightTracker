import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { assertWasmBuildFresh } from './wasm-host.ts';

export interface VerifyShippedWasmOptions {
  readonly repoRoot: string;
}

export interface ShippedWasmIsolationResult {
  readonly wasmBindgenDependents: readonly string[];
  readonly engineDependencies: readonly string[];
  readonly shippedImports: readonly string[];
  readonly shippedExportsMatchKeptList: boolean;
  readonly shippedImportsMatchKeptList: boolean;
  readonly leakedTestExports: readonly string[];
  readonly twoInstancesHaveDistinctMemories: boolean;
  readonly numericSmokeRoundTripOk: boolean;
  readonly liveSessionsAfterClose: number;
}

export interface ShippedWasmDeterminismResult {
  readonly distinctCheckoutPaths: boolean;
  readonly distinctCargoHomes: boolean;
  readonly firstSha256: string;
  readonly secondSha256: string;
  readonly wasmByteLength: number;
}

interface ShippedNumericExports {
  readonly memory: WebAssembly.Memory;
  readonly lt_input_buf_ptr: (len: number) => number;
  readonly lt_out_ptr: () => number;
  readonly lt_out_len: () => number;
  readonly lt_format_of: (len: number) => number;
  readonly lt_song_open: (len: number) => number;
  readonly lt_song_free: (song: number) => number;
  readonly lt_song_facts: (song: number) => number;
  readonly lt_song_words: (song: number) => number;
  readonly lt_song_count: (song: number) => number;
  readonly lt_song_measure: (song: number, sampleRate: number) => number;
  readonly lt_song_measure_subsong: (song: number, songIndex: number, sampleRate: number) => number;
  readonly lt_engine_new: (song: number, sampleRate: number, mode: number) => number;
  readonly lt_engine_new_subsong: (song: number, songIndex: number, sampleRate: number, mode: number) => number;
  readonly lt_engine_free: (engine: number) => number;
  readonly lt_engine_render_left_ptr: (engine: number) => number;
  readonly lt_engine_render_right_ptr: (engine: number) => number;
  readonly lt_engine_render: (engine: number, frames: number, mono: number) => number;
  readonly lt_engine_view_ptr: (engine: number) => number;
  readonly lt_engine_view_len: (engine: number) => number;
  readonly lt_engine_view: (engine: number) => number;
  readonly lt_engine_seek: (engine: number, order: number, row: number) => number;
  readonly lt_engine_seek_frame: (engine: number, frame: number) => number;
  readonly lt_engine_set_muted: (engine: number, channel: number, muted: number) => number;
  readonly lt_engine_set_mode: (engine: number, mode: number) => number;
  readonly lt_engine_mode: (engine: number) => number;
  readonly lt_engine_set_stereo_separation: (engine: number, percent: number) => number;
  readonly lt_engine_stereo_separation: (engine: number) => number;
  readonly lt_engine_interpolation: (engine: number) => number;
  readonly lt_engine_set_interpolation: (engine: number, mode: number) => number;
  readonly lt_engine_mod_filter: (engine: number) => number;
  readonly lt_engine_set_mod_filter: (engine: number, model: number) => number;
  readonly lt_engine_gain_db: (engine: number) => number;
  readonly lt_engine_set_gain_db: (engine: number, db: number) => number;
  readonly lt_engine_loop_count: (engine: number) => number;
  readonly lt_engine_ended: (engine: number) => number;
  readonly lt_engine_song_frame: (engine: number) => number;
  readonly lt_live_sessions: () => number;
}

const U32_MAX = 0xffff_ffff;
const TEST_EXPORT_PATTERN = /^test_|TestSongHandle|TestEngineHandle|TestOpenResult/i;
const DESKTOP_ONLY_CRATES = new Set([
  'lighttracker-cli',
  'lighttracker-cli-core',
  'lighttracker-gtk',
  'lighttracker-app',
  'lighttracker-fixtures',
]);
const SCRUBBED_BUILD_ENV_KEYS = [
  'CARGO_TARGET_DIR',
  'CARGO_BUILD_TARGET_DIR',
  'RUSTFLAGS',
  'CARGO_ENCODED_RUSTFLAGS',
  'CARGO_BUILD_RUSTFLAGS',
  'CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS',
  'RUSTC',
  'RUSTC_WRAPPER',
  'RUSTC_WORKSPACE_WRAPPER',
] as const;

function readKeptLines(absPath: string): readonly string[] {
  return readFileSync(absPath, 'utf8')
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

function isWasmBindgenCrate(name: string): boolean {
  return (
    name === 'wasm-bindgen' ||
    name.startsWith('wasm-bindgen-') ||
    name === 'js-sys' ||
    name === 'web-sys' ||
    name === 'lighttracker-wasm'
  );
}

function runCargoCommand(repoRoot: string, args: readonly string[]): string {
  const res = spawnSync('cargo', args, {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.error !== undefined) {
    throw new Error(`cargo ${args.join(' ')} spawn error: ${res.error.message}`);
  }
  if (res.status !== 0) {
    throw new Error(`cargo ${args.join(' ')} failed (${String(res.status)}):\n${res.stderr}`);
  }
  return res.stdout;
}

function runCargoTree(repoRoot: string, args: readonly string[]): readonly string[] {
  return runCargoCommand(repoRoot, ['tree', '--locked', ...args])
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

function findWorkspaceWasmBindgenDependents(repoRoot: string): readonly string[] {
  const rawMetadata = runCargoCommand(repoRoot, ['metadata', '--locked', '--no-deps', '--format-version', '1']);
  const parsed: unknown = JSON.parse(rawMetadata);
  if (
    typeof parsed !== 'object' ||
    parsed === null ||
    !('packages' in parsed) ||
    !Array.isArray(parsed.packages)
  ) {
    throw new Error('cargo metadata missing packages array');
  }
  const packages: readonly unknown[] = parsed.packages;
  const workspaceNames = new Set<string>();
  const dependents = new Set<string>();
  for (const pkg of packages) {
    if (
      typeof pkg !== 'object' ||
      pkg === null ||
      !('name' in pkg) ||
      typeof pkg.name !== 'string' ||
      !('dependencies' in pkg) ||
      !Array.isArray(pkg.dependencies)
    ) {
      continue;
    }
    workspaceNames.add(pkg.name);
    const deps: readonly unknown[] = pkg.dependencies;
    for (const dep of deps) {
      if (typeof dep === 'object' && dep !== null && 'name' in dep && typeof dep.name === 'string') {
        if (isWasmBindgenCrate(dep.name)) {
          dependents.add(pkg.name);
        }
      }
    }
  }

  const hostReverse = runCargoTree(repoRoot, ['-i', 'wasm-bindgen', '--all-features', '--prefix', 'none']);
  for (const line of hostReverse) {
    const name = (line.split(' ')[0] ?? '').trim();
    if (workspaceNames.has(name)) {
      dependents.add(name);
    }
  }

  for (const pkg of workspaceNames) {
    if (pkg === 'lighttracker-wasm' || DESKTOP_ONLY_CRATES.has(pkg)) continue;
    const featureArgs = pkg === 'lighttracker-transport' ? [] : ['--all-features'];
    const wasmLines = runCargoTree(repoRoot, [
      '-p',
      pkg,
      '--target',
      'wasm32-unknown-unknown',
      ...featureArgs,
      '--prefix',
      'none',
    ]);
    for (const line of wasmLines) {
      const name = (line.split(' ')[0] ?? '').trim();
      if (isWasmBindgenCrate(name)) {
        dependents.add(pkg);
        break;
      }
    }
  }

  return [...dependents].sort();
}

function callNumeric(exportsObj: WebAssembly.Exports, name: string, ...args: readonly number[]): number {
  const fn: unknown = exportsObj[name];
  if (typeof fn !== 'function') {
    throw new Error(`missing exported numeric function '${name}'`);
  }
  const result: unknown = Reflect.apply(fn, undefined, args);
  if (typeof result !== 'number') {
    throw new Error(`exported function '${name}' returned non-number`);
  }
  return result;
}

function toUnsigned(value: number): number {
  return value >>> 0;
}

function bindNumericExports(instance: WebAssembly.Instance): ShippedNumericExports {
  const raw = instance.exports;
  const mem: unknown = raw['memory'];
  if (!(mem instanceof WebAssembly.Memory)) {
    throw new Error('shipped WebAssembly instance missing exported memory');
  }
  return {
    memory: mem,
    lt_input_buf_ptr: (len) => toUnsigned(callNumeric(raw, 'lt_input_buf_ptr', len)),
    lt_out_ptr: () => toUnsigned(callNumeric(raw, 'lt_out_ptr')),
    lt_out_len: () => toUnsigned(callNumeric(raw, 'lt_out_len')),
    lt_format_of: (len) => toUnsigned(callNumeric(raw, 'lt_format_of', len)),
    lt_song_open: (len) => toUnsigned(callNumeric(raw, 'lt_song_open', len)),
    lt_song_free: (song) => toUnsigned(callNumeric(raw, 'lt_song_free', song)),
    lt_song_facts: (song) => toUnsigned(callNumeric(raw, 'lt_song_facts', song)),
    lt_song_words: (song) => toUnsigned(callNumeric(raw, 'lt_song_words', song)),
    lt_song_count: (song) => toUnsigned(callNumeric(raw, 'lt_song_count', song)),
    lt_song_measure: (song, rate) => toUnsigned(callNumeric(raw, 'lt_song_measure', song, rate)),
    lt_song_measure_subsong: (song, idx, rate) =>
      toUnsigned(callNumeric(raw, 'lt_song_measure_subsong', song, idx, rate)),
    lt_engine_new: (song, rate, mode) => toUnsigned(callNumeric(raw, 'lt_engine_new', song, rate, mode)),
    lt_engine_new_subsong: (song, idx, rate, mode) =>
      toUnsigned(callNumeric(raw, 'lt_engine_new_subsong', song, idx, rate, mode)),
    lt_engine_free: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_free', eng)),
    lt_engine_render_left_ptr: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_render_left_ptr', eng)),
    lt_engine_render_right_ptr: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_render_right_ptr', eng)),
    lt_engine_render: (eng, frames, mono) => toUnsigned(callNumeric(raw, 'lt_engine_render', eng, frames, mono)),
    lt_engine_view_ptr: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_view_ptr', eng)),
    lt_engine_view_len: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_view_len', eng)),
    lt_engine_view: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_view', eng)),
    lt_engine_seek: (eng, order, row) => toUnsigned(callNumeric(raw, 'lt_engine_seek', eng, order, row)),
    lt_engine_seek_frame: (eng, frame) => toUnsigned(callNumeric(raw, 'lt_engine_seek_frame', eng, frame)),
    lt_engine_set_muted: (eng, ch, muted) => toUnsigned(callNumeric(raw, 'lt_engine_set_muted', eng, ch, muted)),
    lt_engine_set_mode: (eng, mode) => toUnsigned(callNumeric(raw, 'lt_engine_set_mode', eng, mode)),
    lt_engine_mode: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_mode', eng)),
    lt_engine_set_stereo_separation: (eng, pct) =>
      toUnsigned(callNumeric(raw, 'lt_engine_set_stereo_separation', eng, pct)),
    lt_engine_stereo_separation: (eng) => callNumeric(raw, 'lt_engine_stereo_separation', eng),
    lt_engine_interpolation: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_interpolation', eng)),
    lt_engine_set_interpolation: (eng, mode) =>
      toUnsigned(callNumeric(raw, 'lt_engine_set_interpolation', eng, mode)),
    lt_engine_mod_filter: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_mod_filter', eng)),
    lt_engine_set_mod_filter: (eng, model) =>
      toUnsigned(callNumeric(raw, 'lt_engine_set_mod_filter', eng, model)),
    lt_engine_gain_db: (eng) => callNumeric(raw, 'lt_engine_gain_db', eng),
    lt_engine_set_gain_db: (eng, db) => toUnsigned(callNumeric(raw, 'lt_engine_set_gain_db', eng, db)),
    lt_engine_loop_count: (eng) => callNumeric(raw, 'lt_engine_loop_count', eng),
    lt_engine_ended: (eng) => toUnsigned(callNumeric(raw, 'lt_engine_ended', eng)),
    lt_engine_song_frame: (eng) => callNumeric(raw, 'lt_engine_song_frame', eng),
    lt_live_sessions: () => toUnsigned(callNumeric(raw, 'lt_live_sessions')),
  };
}

function stageBytes(wasm: ShippedNumericExports, bytes: Uint8Array): boolean {
  const ptr = wasm.lt_input_buf_ptr(bytes.byteLength);
  if (bytes.byteLength > 0 && ptr === 0) return false;
  new Uint8Array(wasm.memory.buffer, ptr, bytes.byteLength).set(bytes);
  return true;
}

function readOutMagic(wasm: ShippedNumericExports): string {
  const ptr = wasm.lt_out_ptr();
  const len = wasm.lt_out_len();
  if (len < 5) return '';
  const bytes = new Uint8Array(wasm.memory.buffer, ptr, 5);
  return String.fromCharCode(bytes[0] ?? 0, bytes[1] ?? 0, bytes[2] ?? 0, bytes[3] ?? 0) + `\\x${String(bytes[4] ?? 0)}`;
}

function runNumericSmokeRoundTrip(
  wasmA: ShippedNumericExports,
  wasmB: ShippedNumericExports,
  demoBytes: Uint8Array,
): boolean {
  const junk = new Uint8Array([0x01, 0x02, 0x03, 0x04]);
  if (!stageBytes(wasmA, junk)) return false;
  if (wasmA.lt_format_of(junk.byteLength) !== U32_MAX) return false;
  if (!stageBytes(wasmA, junk)) return false;
  if (wasmA.lt_song_open(junk.byteLength) !== 0) return false;
  if (readOutMagic(wasmA) !== 'LTWE\\x1') return false;
  if (wasmA.lt_live_sessions() !== 0) return false;

  if (!stageBytes(wasmA, demoBytes)) return false;
  if (wasmA.lt_format_of(demoBytes.byteLength) !== 0) return false;
  if (!stageBytes(wasmA, demoBytes)) return false;
  const songA = wasmA.lt_song_open(demoBytes.byteLength);
  if (songA < 1) return false;

  if (!stageBytes(wasmB, demoBytes)) return false;
  const songB = wasmB.lt_song_open(demoBytes.byteLength);
  if (songB < 1) return false;

  let freedOk = true;
  try {
    if (wasmA.lt_live_sessions() !== 1 || wasmB.lt_live_sessions() !== 1) return false;
    if (wasmA.lt_song_facts(songA) !== 1 || readOutMagic(wasmA) !== 'LTWP\\x1') return false;
    if (wasmA.lt_song_words(songA) !== 1 || readOutMagic(wasmA) !== 'LTWS\\x1') return false;
    if (wasmA.lt_song_count(songA) !== 1 || wasmA.lt_song_count(999) !== 0) return false;
    if (wasmA.lt_song_measure(songA, 48_000) !== 1 || readOutMagic(wasmA) !== 'LTWT\\x1') return false;
    if (wasmA.lt_song_measure_subsong(songA, 0, 48_000) !== 1 || readOutMagic(wasmA) !== 'LTWT\\x1') return false;
    if (wasmA.lt_song_measure_subsong(songA, 1, 48_000) !== 0) return false;
    if (wasmA.lt_engine_new_subsong(songA, 1, 48_000, 0) !== 0) return false;

    const passPtr = wasmA.lt_out_ptr();
    const passDv = new DataView(wasmA.memory.buffer, passPtr, wasmA.lt_out_len());
    const passSeconds = passDv.getFloat64(21, true);
    if (!(Number.isFinite(passSeconds) && passSeconds > 0)) return false;

    const subEng = wasmA.lt_engine_new_subsong(songA, 0, 48_000, 0);
    if (subEng < 1 || wasmA.lt_engine_free(subEng) !== 1) return false;

    const engineA = wasmA.lt_engine_new(songA, 48_000, 0);
    if (engineA < 1) return false;
    try {
      if (wasmA.lt_live_sessions() !== 2 || wasmB.lt_live_sessions() !== 1) return false;
      if (wasmA.lt_engine_mode(engineA) !== 0) return false;
      if (wasmA.lt_engine_set_stereo_separation(engineA, 60) !== 1) return false;
      if (wasmA.lt_engine_stereo_separation(engineA) !== 60) return false;
      if (wasmA.lt_engine_set_stereo_separation(engineA, Number.NaN) !== 0) return false;
      if (wasmA.lt_engine_stereo_separation(engineA) !== 60) return false;
      if (wasmA.lt_engine_interpolation(engineA) !== 1) return false;
      if (wasmA.lt_engine_set_interpolation(engineA, 2) !== 1 || wasmA.lt_engine_interpolation(engineA) !== 2) {
        return false;
      }
      if (wasmA.lt_engine_set_interpolation(engineA, 9) !== 0 || wasmA.lt_engine_interpolation(engineA) !== 2) {
        return false;
      }
      if (wasmA.lt_engine_set_interpolation(engineA, 1) !== 1) return false;
      if (wasmA.lt_engine_mod_filter(engineA) !== 0) return false;
      if (wasmA.lt_engine_set_mod_filter(engineA, 2) !== 1 || wasmA.lt_engine_mod_filter(engineA) !== 2) {
        return false;
      }
      if (wasmA.lt_engine_set_mod_filter(engineA, 3) !== 0 || wasmA.lt_engine_mod_filter(engineA) !== 2) {
        return false;
      }
      if (wasmA.lt_engine_set_mod_filter(engineA, 0) !== 1) return false;
      if (wasmA.lt_engine_gain_db(engineA) !== 0) return false;
      if (wasmA.lt_engine_set_gain_db(engineA, -6) !== 1 || wasmA.lt_engine_gain_db(engineA) !== -6) return false;
      if (wasmA.lt_engine_set_gain_db(engineA, Number.NaN) !== 0 || wasmA.lt_engine_gain_db(engineA) !== -6) {
        return false;
      }
      if (wasmA.lt_engine_set_gain_db(engineA, 0) !== 1 || wasmA.lt_engine_gain_db(engineA) !== 0) return false;
      if (wasmA.lt_engine_loop_count(engineA) !== 0) return false;
      if (wasmA.lt_engine_render(engineA, U32_MAX, 0) !== U32_MAX) return false;

      let nonZeroSamples = 0;
      for (let q = 0; q < 16; q++) {
        if (wasmA.lt_engine_render(engineA, 128, 0) !== 128) return false;
        const leftPtr = wasmA.lt_engine_render_left_ptr(engineA);
        const rightPtr = wasmA.lt_engine_render_right_ptr(engineA);
        const left = new Float32Array(wasmA.memory.buffer, leftPtr, 128);
        const right = new Float32Array(wasmA.memory.buffer, rightPtr, 128);
        for (let i = 0; i < 128; i++) {
          const l = left[i] ?? Number.NaN;
          const r = right[i] ?? Number.NaN;
          if (!Number.isFinite(l) || !Number.isFinite(r)) return false;
          if (l !== 0 || r !== 0) nonZeroSamples++;
        }
      }
      if (nonZeroSamples === 0) return false;

      if (wasmA.lt_engine_render(engineA, 256, 1) !== 256) return false;
      if (wasmA.lt_engine_view(engineA) !== 1) return false;
      const viewPtr = wasmA.lt_engine_view_ptr(engineA);
      const viewLen = wasmA.lt_engine_view_len(engineA);
      if (viewLen < 13) return false;
      const viewArr = new Float64Array(wasmA.memory.buffer, viewPtr, viewLen);
      const frames = viewArr[8] ?? 0;
      const seconds = viewArr[9] ?? 0;
      const chCount = viewArr[11] ?? 0;
      const loopCount = viewArr[12] ?? -1;
      if (
        !(
          frames === 16 * 128 + 256 &&
          Number.isFinite(seconds) &&
          seconds > 0 &&
          chCount > 0 &&
          loopCount === 0 &&
          viewLen === 13 + chCount * 9
        )
      ) {
        return false;
      }

      if (wasmA.lt_engine_song_frame(engineA) <= 0) return false;
      if (wasmA.lt_engine_ended(engineA) !== 0) return false;
      if (wasmA.lt_engine_seek(engineA, Number.NaN, 0) !== 0) return false;
      if (wasmA.lt_engine_seek(engineA, 0, 0) !== 1) return false;
      if (wasmA.lt_engine_song_frame(engineA) !== 0) return false;
      if (wasmA.lt_engine_seek_frame(engineA, 48_000) !== 1) return false;
      const soughtFrame = wasmA.lt_engine_song_frame(engineA);
      if (!(Number.isFinite(soughtFrame) && soughtFrame > 0 && soughtFrame <= 48_000)) return false;
      if (wasmA.lt_engine_set_muted(engineA, 0, 1) !== 1) return false;
      if (wasmA.lt_engine_set_mode(engineA, 1) !== 1) return false;
      if (wasmA.lt_engine_mode(engineA) !== 1) return false;
      if (wasmA.lt_engine_set_mode(engineA, 9) !== 0) return false;
    } finally {
      const firstEngineFree = wasmA.lt_engine_free(engineA);
      const secondEngineFree = wasmA.lt_engine_free(engineA);
      if (firstEngineFree !== 1 || secondEngineFree !== 0) freedOk = false;
    }
  } finally {
    const firstSongA = wasmA.lt_song_free(songA);
    const secondSongA = wasmA.lt_song_free(songA);
    const firstSongB = wasmB.lt_song_free(songB);
    const secondSongB = wasmB.lt_song_free(songB);
    if (firstSongA !== 1 || secondSongA !== 0 || firstSongB !== 1 || secondSongB !== 0) freedOk = false;
  }
  return freedOk;
}

export function verifyShippedWasmIsolationAndInstances(
  options: VerifyShippedWasmOptions,
): ShippedWasmIsolationResult {
  const { repoRoot } = options;
  assertWasmBuildFresh();

  const wasmBindgenDependents = findWorkspaceWasmBindgenDependents(repoRoot);

  const engineLines = runCargoTree(repoRoot, [
    '-p',
    'lighttracker-engine',
    '-e',
    'normal',
    '--target',
    'all',
    '--all-features',
    '--prefix',
    'none',
  ]);
  const engineDependencies = [
    ...new Set(
      engineLines
        .map((line) => (line.split(' (')[0] ?? '').trim())
        .filter((entry) => entry.length > 0),
    ),
  ].sort();

  const shippedWasmPath = join(repoRoot, 'target/wasm-shipped/lighttracker_wasm_bg.wasm');
  const compiled = new WebAssembly.Module(readFileSync(shippedWasmPath));

  const actualExports = WebAssembly.Module.exports(compiled)
    .map((entry) => entry.name)
    .sort();
  const keptExports = readKeptLines(join(repoRoot, 'crates/lighttracker-wasm/shipped-exports.txt'));
  const shippedExportsMatchKeptList = actualExports.join('\n') === keptExports.join('\n');

  const shippedImports = WebAssembly.Module.imports(compiled)
    .map((entry) => `${entry.module}.${entry.name}`)
    .sort();
  const keptImports = readKeptLines(join(repoRoot, 'crates/lighttracker-wasm/shipped-imports.txt'));
  const shippedImportsMatchKeptList = shippedImports.join('\n') === keptImports.join('\n');

  const leakedTestExports = actualExports.filter((name) => TEST_EXPORT_PATTERN.test(name));

  const instA = new WebAssembly.Instance(compiled, {});
  const instB = new WebAssembly.Instance(compiled, {});
  const wasmA = bindNumericExports(instA);
  const wasmB = bindNumericExports(instB);

  let twoInstancesHaveDistinctMemories = wasmA.memory !== wasmB.memory;
  if (twoInstancesHaveDistinctMemories) {
    const ptrA = wasmA.lt_input_buf_ptr(16);
    const ptrB = wasmB.lt_input_buf_ptr(16);
    if (ptrA === 0 || ptrB === 0) {
      twoInstancesHaveDistinctMemories = false;
    } else {
      const viewA = new Uint8Array(wasmA.memory.buffer, ptrA, 16);
      const viewB = new Uint8Array(wasmB.memory.buffer, ptrB, 16);
      viewA.fill(0xa5);
      viewB.fill(0x5a);
      twoInstancesHaveDistinctMemories = viewA[0] === 0xa5 && viewB[0] === 0x5a;
    }
  }

  const demoBytes = new Uint8Array(readFileSync(join(repoRoot, 'web/public/demo.xm')));
  const numericSmokeRoundTripOk = runNumericSmokeRoundTrip(wasmA, wasmB, demoBytes);
  const liveSessionsAfterClose = wasmA.lt_live_sessions() + wasmB.lt_live_sessions();

  return {
    wasmBindgenDependents,
    engineDependencies,
    shippedImports,
    shippedExportsMatchKeptList,
    shippedImportsMatchKeptList,
    leakedTestExports,
    twoInstancesHaveDistinctMemories,
    numericSmokeRoundTripOk,
    liveSessionsAfterClose,
  };
}

function populateMinimalCheckout(repoRoot: string, destDir: string): void {
  for (const rel of ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml']) {
    cpSync(join(repoRoot, rel), join(destDir, rel));
  }
  mkdirSync(join(destDir, 'scripts'), { recursive: true });
  cpSync(join(repoRoot, 'scripts/build-wasm-shipped.ts'), join(destDir, 'scripts/build-wasm-shipped.ts'));
  cpSync(join(repoRoot, 'crates'), join(destDir, 'crates'), {
    recursive: true,
    filter: (src) => !src.endsWith('/target') && !src.endsWith('\\target'),
  });
}

function seedCargoHome(destCargoHome: string): boolean {
  const envCargoHome = process.env['CARGO_HOME'];
  const sourceCargoHome =
    envCargoHome !== undefined && envCargoHome.length > 0 ? resolve(envCargoHome) : join(homedir(), '.cargo');
  const sourceRegistry = join(sourceCargoHome, 'registry');
  const sourceCache = join(sourceRegistry, 'cache');
  const sourceIndex = join(sourceRegistry, 'index');
  if (!existsSync(sourceCache) || !existsSync(sourceIndex)) {
    return false;
  }
  const destRegistry = join(destCargoHome, 'registry');
  mkdirSync(destRegistry, { recursive: true });
  cpSync(sourceCache, join(destRegistry, 'cache'), { recursive: true });
  cpSync(sourceIndex, join(destRegistry, 'index'), { recursive: true });
  return true;
}

function buildIsolatedShippedWasm(
  checkoutDir: string,
  cargoHomeDir: string,
  offline: boolean,
): { readonly sha256: string; readonly byteLength: number } {
  const envEntries = new Map<string, string>();
  for (const [key, value] of Object.entries(process.env)) {
    if (value !== undefined) envEntries.set(key, value);
  }
  for (const key of SCRUBBED_BUILD_ENV_KEYS) {
    envEntries.delete(key);
  }
  envEntries.set('CARGO_HOME', cargoHomeDir);
  const childEnv: NodeJS.ProcessEnv = Object.fromEntries(envEntries);

  const args = ['scripts/build-wasm-shipped.ts', ...(offline ? ['--offline'] : [])];
  const res = spawnSync(process.execPath, args, {
    cwd: checkoutDir,
    env: childEnv,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.error !== undefined) {
    throw new Error(
      `isolated build-wasm-shipped spawn error in ${checkoutDir} (CARGO_HOME=${cargoHomeDir}): ${res.error.message}`,
    );
  }
  if (res.status !== 0) {
    throw new Error(
      `isolated build-wasm-shipped failed in ${checkoutDir} (CARGO_HOME=${cargoHomeDir}):\n${res.stdout}\n${res.stderr}`,
    );
  }
  const wasmPath = join(checkoutDir, 'target/wasm-shipped/lighttracker_wasm_bg.wasm');
  const bytes = readFileSync(wasmPath);
  const sha256 = createHash('sha256').update(bytes).digest('hex');
  return { sha256, byteLength: bytes.byteLength };
}

export function verifyShippedWasmDeterminismAcrossHomes(
  options: VerifyShippedWasmOptions,
): ShippedWasmDeterminismResult {
  const { repoRoot } = options;
  const checkoutA = mkdtempSync(join(tmpdir(), 'lt-wasm-a-'));
  const checkoutB = mkdtempSync(join(tmpdir(), 'lt-wasm second checkout-b-'));
  const homeA = mkdtempSync(join(tmpdir(), 'lt-cargo-a-'));
  const homeB = mkdtempSync(join(tmpdir(), 'lt-cargo home two-b-'));

  try {
    populateMinimalCheckout(repoRoot, checkoutA);
    populateMinimalCheckout(repoRoot, checkoutB);
    const offlineA = seedCargoHome(homeA);
    const offlineB = seedCargoHome(homeB);

    const distinctCheckoutPaths = realpathSync(checkoutA) !== realpathSync(checkoutB);
    const distinctCargoHomes = realpathSync(homeA) !== realpathSync(homeB);

    const first = buildIsolatedShippedWasm(checkoutA, homeA, offlineA);
    const second = buildIsolatedShippedWasm(checkoutB, homeB, offlineB);

    return {
      distinctCheckoutPaths,
      distinctCargoHomes,
      firstSha256: first.sha256,
      secondSha256: second.sha256,
      wasmByteLength: first.byteLength,
    };
  } finally {
    rmSync(checkoutA, { recursive: true, force: true });
    rmSync(checkoutB, { recursive: true, force: true });
    rmSync(homeA, { recursive: true, force: true });
    rmSync(homeB, { recursive: true, force: true });
  }
}
