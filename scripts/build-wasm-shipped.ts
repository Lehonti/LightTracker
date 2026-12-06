import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const PINNED_RUST_VERSION = '1.97.0';
const PINNED_WASM_BINDGEN_VERSION = '0.2.130';
const PINNED_WASM_OPT_VERSION = '132';

const WASM_OPT_FLAGS = [
  '-Os',
  '--enable-bulk-memory',
  '--enable-bulk-memory-opt',
  '--enable-nontrapping-float-to-int',
  '--enable-sign-ext',
  '--enable-mutable-globals',
  '--enable-multivalue',
  '--enable-reference-types',
] as const;

const SCRUBBED_CARGO_ENV_KEYS = [
  'RUSTFLAGS',
  'CARGO_ENCODED_RUSTFLAGS',
  'CARGO_BUILD_RUSTFLAGS',
  'CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS',
  'CARGO_BUILD_TARGET_DIR',
  'RUSTC',
  'RUSTC_WRAPPER',
  'RUSTC_WORKSPACE_WRAPPER',
] as const;

export function fail(message: string): never {
  process.stderr.write(`build-wasm-shipped: ${message}\n`);
  process.exit(1);
}

function captureCommand(
  command: string,
  args: readonly string[],
  cwd: string,
): {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly missing: boolean;
} {
  const result = spawnSync(command, [...args], {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const missing = result.error !== undefined && 'code' in result.error && result.error.code === 'ENOENT';
  const stdout = typeof result.stdout === 'string' ? result.stdout : '';
  const stderr = typeof result.stderr === 'string' ? result.stderr : (result.error?.message ?? '');
  return { status: result.status, stdout, stderr, missing };
}

function buildChildEnv(extraEnv?: Readonly<Record<string, string | undefined>>): NodeJS.ProcessEnv {
  if (extraEnv === undefined) return process.env;
  const entries = new Map<string, string>();
  for (const [key, value] of Object.entries(process.env)) {
    if (value !== undefined) entries.set(key, value);
  }
  for (const [key, value] of Object.entries(extraEnv)) {
    if (value === undefined) {
      entries.delete(key);
    } else {
      entries.set(key, value);
    }
  }
  return Object.fromEntries(entries);
}

export function runCommand(
  command: string,
  args: readonly string[],
  cwd: string,
  extraEnv?: Readonly<Record<string, string | undefined>>,
): void {
  const label = `${command} ${args.join(' ')}`;
  const result = spawnSync(command, [...args], {
    cwd,
    env: buildChildEnv(extraEnv),
    stdio: ['ignore', 'inherit', 'inherit'],
  });
  if (result.error !== undefined) {
    const isMissing = 'code' in result.error && result.error.code === 'ENOENT';
    if (isMissing) {
      fail(`missing required tool '${command}' on PATH`);
    }
    fail(`failed to launch '${label}': ${result.error.message}`);
  }
  if (result.status !== 0) {
    fail(`'${label}' exited with status ${String(result.status)}`);
  }
}

export function verifyPinnedTools(repoRoot: string): string {
  const rustc = captureCommand('rustc', ['--version'], repoRoot);
  if (rustc.missing || rustc.status !== 0) {
    fail(`missing required tool 'rustc' (expected ${PINNED_RUST_VERSION})`);
  }
  const escapedRust = PINNED_RUST_VERSION.replaceAll('.', '\\.');
  if (!new RegExp(`^rustc ${escapedRust} \\(`).test(rustc.stdout.trim())) {
    fail(`expected exact rustc ${PINNED_RUST_VERSION}, got '${rustc.stdout.trim()}'`);
  }

  const sysroot = captureCommand('rustc', ['--print', 'sysroot'], repoRoot);
  if (sysroot.missing || sysroot.status !== 0 || sysroot.stdout.trim().length === 0) {
    fail(`failed to resolve rustc sysroot: ${sysroot.stderr.trim()}`);
  }

  const bindgen = captureCommand('wasm-bindgen', ['--version'], repoRoot);
  if (bindgen.missing || bindgen.status !== 0) {
    fail(
      `missing required tool 'wasm-bindgen' on PATH (install with 'cargo install wasm-bindgen-cli --version ${PINNED_WASM_BINDGEN_VERSION} --locked')`,
    );
  }
  if (bindgen.stdout.trim() !== `wasm-bindgen ${PINNED_WASM_BINDGEN_VERSION}`) {
    fail(`expected 'wasm-bindgen ${PINNED_WASM_BINDGEN_VERSION}', got '${bindgen.stdout.trim()}'`);
  }

  const cargoLockPath = join(repoRoot, 'Cargo.lock');
  if (!existsSync(cargoLockPath)) {
    fail('missing Cargo.lock');
  }
  const cargoLock = readFileSync(cargoLockPath, 'utf8').replaceAll('\r\n', '\n');
  const lockVersions = Array.from(
    cargoLock.matchAll(/\[\[package\]\]\nname = "wasm-bindgen"\nversion = "([^"]+)"/g),
    (match) => match[1] ?? '',
  );
  if (lockVersions.length === 0 || lockVersions.some((version) => version !== PINNED_WASM_BINDGEN_VERSION)) {
    fail(
      `Cargo.lock wasm-bindgen versions (${lockVersions.length > 0 ? lockVersions.join(', ') : 'absent'}) must match CLI ${PINNED_WASM_BINDGEN_VERSION}`,
    );
  }

  const wasmOpt = captureCommand('wasm-opt', ['--version'], repoRoot);
  if (wasmOpt.missing || wasmOpt.status !== 0) {
    fail(`missing required tool 'wasm-opt' on PATH (expected binaryen version ${PINNED_WASM_OPT_VERSION})`);
  }
  if (!new RegExp(`^wasm-opt version ${PINNED_WASM_OPT_VERSION}(?:\\s|$)`).test(wasmOpt.stdout.trim())) {
    fail(`expected 'wasm-opt version ${PINNED_WASM_OPT_VERSION}', got '${wasmOpt.stdout.trim()}'`);
  }

  return sysroot.stdout.trim();
}

function readKeptLines(absPath: string): readonly string[] {
  if (!existsSync(absPath)) {
    fail(`missing manifest '${absPath}'`);
  }
  return readFileSync(absPath, 'utf8')
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

export function resolveNonEmptyEnvPath(baseDir: string, envValue: string | undefined, fallback: string): string {
  if (envValue !== undefined && envValue.length > 0) {
    return resolve(baseDir, envValue);
  }
  return resolve(baseDir, fallback);
}

function addRemapPair(pairs: Map<string, string>, rawPath: string, alias: string): void {
  const normalized = resolve(rawPath);
  pairs.set(normalized, alias);
  if (existsSync(normalized)) {
    const real = realpathSync(normalized);
    if (real !== normalized) {
      pairs.set(real, alias);
    }
  }
}

function buildEncodedRustFlags(repoRoot: string, targetDir: string, sysroot: string): string {
  const cargoHome = resolveNonEmptyEnvPath(repoRoot, process.env['CARGO_HOME'], join(homedir(), '.cargo'));
  // Prebuilt rustc 1.97.0 wasm32 libstd records +reference-types; override wasm-ld features so wasm-bindgen emits zero externref imports.
  const flags: string[] = [
    '-C',
    'target-feature=-reference-types',
    '-C',
    'link-arg=--no-check-features',
    '-C',
    'link-arg=--features=bulk-memory,mutable-globals,sign-ext,nontrapping-fptoint,multivalue',
  ];

  const remaps = new Map<string, string>();
  addRemapPair(remaps, repoRoot, '/src');
  addRemapPair(remaps, targetDir, '/src/target');
  addRemapPair(remaps, cargoHome, '/cargo');
  addRemapPair(remaps, sysroot, '/rustc');

  // rustc evaluates --remap-path-prefix last-match-wins; sort shortest-first so nested paths match their specific alias.
  const sorted = [...remaps.entries()].sort((a, b) => a[0].length - b[0].length || a[0].localeCompare(b[0]));
  for (const [from, alias] of sorted) {
    flags.push(`--remap-path-prefix=${from}=${alias}`);
  }
  return flags.join('\x1f');
}

function verifyShippedInterface(repoRoot: string, shippedOutDir: string, shippedWasmPath: string): void {
  const shippedBytes = readFileSync(shippedWasmPath);
  const compiled = new WebAssembly.Module(shippedBytes);

  const actualExports = WebAssembly.Module.exports(compiled)
    .map((entry) => entry.name)
    .sort();
  const expectedExports = readKeptLines(join(repoRoot, 'crates/lighttracker-wasm/shipped-exports.txt'));
  if (actualExports.join('\n') !== expectedExports.join('\n')) {
    rmSync(shippedOutDir, { recursive: true, force: true });
    fail(
      `shipped WebAssembly exports mismatch against crates/lighttracker-wasm/shipped-exports.txt:\n  expected: ${expectedExports.join(', ')}\n  actual:   ${actualExports.join(', ')}`,
    );
  }

  const actualImports = WebAssembly.Module.imports(compiled)
    .map((entry) => `${entry.module}.${entry.name}`)
    .sort();
  const expectedImports = readKeptLines(join(repoRoot, 'crates/lighttracker-wasm/shipped-imports.txt'));
  if (actualImports.join('\n') !== expectedImports.join('\n')) {
    rmSync(shippedOutDir, { recursive: true, force: true });
    fail(
      `shipped WebAssembly imports mismatch against crates/lighttracker-wasm/shipped-imports.txt:\n  expected: [${expectedImports.join(', ')}]\n  actual:   [${actualImports.join(', ')}]`,
    );
  }
}

export interface BuildOptions {
  readonly outDir: string | undefined;
  readonly offline: boolean;
  readonly features: readonly string[];
}

export function parseArgs(argv: readonly string[]): BuildOptions {
  let outDir: string | undefined;
  let offline = false;
  const features: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const next = (): string => {
      const value = argv[++i];
      if (value === undefined || value.length === 0) fail(`missing value after ${String(arg)}`);
      return value;
    };
    if (arg === '--out-dir') outDir = next();
    else if (arg === '--features') features.push(next());
    else if (arg === '--offline') offline = true;
    else fail(`unknown argument '${String(arg)}'`);
  }
  return { outDir, offline, features };
}

export function targetDirOf(): string {
  const envTargetDir =
    process.env['CARGO_TARGET_DIR'] !== undefined && process.env['CARGO_TARGET_DIR'].length > 0
      ? process.env['CARGO_TARGET_DIR']
      : process.env['CARGO_BUILD_TARGET_DIR'];
  return resolveNonEmptyEnvPath(REPO_ROOT, envTargetDir, 'target');
}

export function buildShippedWasm(options: BuildOptions): string {
  const sysroot = verifyPinnedTools(REPO_ROOT);
  const targetDir = targetDirOf();
  const shippedOutDir = options.outDir !== undefined ? resolve(options.outDir) : join(targetDir, 'wasm-shipped');
  const cargoArgs = [
    'build',
    '--locked',
    ...(options.offline ? ['--offline'] : []),
    '-p',
    'lighttracker-wasm',
    '--target',
    'wasm32-unknown-unknown',
    '--release',
    '--no-default-features',
    ...options.features.flatMap((feature) => ['--features', feature]),
  ];
  const cargoEnv: Record<string, string | undefined> = {};
  for (const key of SCRUBBED_CARGO_ENV_KEYS) {
    cargoEnv[key] = undefined;
  }
  cargoEnv['CARGO_INCREMENTAL'] = '0';
  cargoEnv['CARGO_TARGET_DIR'] = targetDir;
  cargoEnv['CARGO_ENCODED_RUSTFLAGS'] = buildEncodedRustFlags(REPO_ROOT, targetDir, sysroot);
  runCommand('cargo', cargoArgs, REPO_ROOT, cargoEnv);
  rmSync(shippedOutDir, { recursive: true, force: true });
  mkdirSync(shippedOutDir, { recursive: true });
  const builtWasmPath = join(targetDir, 'wasm32-unknown-unknown/release/lighttracker_wasm.wasm');
  runCommand('wasm-bindgen', ['--target', 'web', '--out-dir', shippedOutDir, builtWasmPath], REPO_ROOT);
  const shippedWasmPath = join(shippedOutDir, 'lighttracker_wasm_bg.wasm');
  runCommand('wasm-opt', [...WASM_OPT_FLAGS, shippedWasmPath, '-o', shippedWasmPath], REPO_ROOT);
  verifyShippedInterface(REPO_ROOT, shippedOutDir, shippedWasmPath);
  return shippedWasmPath;
}

if (import.meta.main) buildShippedWasm(parseArgs(process.argv.slice(2)));
