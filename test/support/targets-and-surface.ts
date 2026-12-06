import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ensureFixturesMaterialized } from './corpus.ts';
import { installStaged } from './staging.ts';
import { assertWasmBuildFresh, loadShippedWasmModule } from './wasm-host.ts';

const WASM_DIGESTS_RUNNER = fileURLToPath(new URL('./wasm-digests-runner.ts', import.meta.url));
const DEBUG_WASM_RUSTFLAGS = [
  '-C',
  'target-feature=-reference-types',
  '-C',
  'link-arg=--no-check-features',
  '-C',
  'link-arg=--features=bulk-memory,mutable-globals,sign-ext,nontrapping-fptoint,multivalue',
].join('\x1f');

export interface CrossTargetBitIdentityOptions {
  readonly repoRoot: string;
  readonly minWalks: number;
}

export type TargetBuildId = 'x86_64-debug' | 'x86_64-release' | 'wasm32-debug' | 'wasm32-release';

export interface CrossTargetBitIdentityResult {
  readonly builds: readonly TargetBuildId[];
  readonly corpusCount: number;
  readonly walkCount: number;
  readonly canonicalLines: readonly string[];
  readonly mismatches: readonly string[];
}

export interface VerifyShippedCrateSurfaceOptions {
  readonly repoRoot: string;
}

export interface ShippedCrateSurfaceResult {
  readonly engineFeaturesInShippedWasm: string;
  readonly shippedWasmExports: readonly string[];
  readonly keptShippedExports: readonly string[];
}

function newestRustSourceMtimeMs(repoRoot: string): number {
  let newest = 0;
  for (const rel of [
    'Cargo.toml',
    'Cargo.lock',
    'rust-toolchain.toml',
    'deny.toml',
    'scripts/build-wasm-shipped.ts',
    'crates/lighttracker-wasm/shipped-exports.txt',
    'crates/lighttracker-wasm/shipped-imports.txt',
    '.cargo/config.toml',
    '.cargo/config',
  ]) {
    const abs = join(repoRoot, rel);
    if (existsSync(abs)) {
      newest = Math.max(newest, statSync(abs).mtimeMs);
    }
  }
  const cratesDir = join(repoRoot, 'crates');
  for (const rel of readdirSync(cratesDir, { recursive: true, encoding: 'utf8' })) {
    const abs = join(cratesDir, rel);
    const stat = statSync(abs, { throwIfNoEntry: false });
    if (stat === undefined || !stat.isFile()) continue;
    newest = Math.max(newest, stat.mtimeMs);
  }
  return newest;
}

function ensureCorpusAndWalks(repoRoot: string): void {
  ensureFixturesMaterialized(repoRoot);
}

function ensureStagedTestBinary(
  repoRoot: string,
  testName: string,
  profileArgs: readonly string[],
  stagedName: string,
): string {
  const stagedPath = join(repoRoot, 'target/verify-bins', stagedName);
  const newestSrc = newestRustSourceMtimeMs(repoRoot);
  if (existsSync(stagedPath) && statSync(stagedPath).mtimeMs >= newestSrc) {
    return stagedPath;
  }

  const args = [
    'test',
    '--locked',
    '-p',
    'lighttracker-engine',
    '--test',
    testName,
    ...profileArgs,
    '--no-run',
    '--message-format=json',
  ];
  const build = spawnSync('cargo', args, {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  if (build.status !== 0) {
    throw new Error(`cargo ${args.join(' ')} failed (${String(build.status)}):\n${build.stderr}`);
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
      typeof parsed === 'object' &&
      parsed !== null &&
      'reason' in parsed &&
      parsed.reason === 'compiler-artifact' &&
      'target' in parsed &&
      typeof parsed.target === 'object' &&
      parsed.target !== null &&
      'name' in parsed.target &&
      parsed.target.name === testName &&
      'executable' in parsed &&
      typeof parsed.executable === 'string'
    ) {
      executable = parsed.executable;
    }
  }
  if (executable === undefined || !existsSync(executable)) {
    throw new Error(`could not locate compiled binary for ${testName}`);
  }
  const verifyDir = join(repoRoot, 'target/verify-bins');
  mkdirSync(verifyDir, { recursive: true });
  installStaged(executable, stagedPath);
  return stagedPath;
}

function ensureDebugShippedWasm(repoRoot: string): string {
  const debugDir = join(repoRoot, 'target/wasm-shipped-debug');
  const wasmBin = join(debugDir, 'lighttracker_wasm_bg.wasm');
  const glueJs = join(debugDir, 'lighttracker_wasm.js');
  const newestSrc = newestRustSourceMtimeMs(repoRoot);
  if (
    existsSync(wasmBin) &&
    existsSync(glueJs) &&
    statSync(wasmBin).mtimeMs >= newestSrc &&
    statSync(glueJs).mtimeMs >= newestSrc
  ) {
    return debugDir;
  }

  const cargoEnv: NodeJS.ProcessEnv = { ...process.env };
  Reflect.deleteProperty(cargoEnv, 'RUSTFLAGS');
  Reflect.deleteProperty(cargoEnv, 'CARGO_BUILD_RUSTFLAGS');
  Reflect.deleteProperty(cargoEnv, 'CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS');
  cargoEnv['CARGO_ENCODED_RUSTFLAGS'] = DEBUG_WASM_RUSTFLAGS;

  const cargoRes = spawnSync(
    'cargo',
    ['build', '--locked', '-p', 'lighttracker-wasm', '--target', 'wasm32-unknown-unknown', '--no-default-features'],
    { cwd: repoRoot, env: cargoEnv, encoding: 'utf8' },
  );
  if (cargoRes.status !== 0) {
    throw new Error(`cargo build wasm32 debug failed (${String(cargoRes.status)}):\n${cargoRes.stderr}`);
  }
  rmSync(debugDir, { recursive: true, force: true });
  mkdirSync(debugDir, { recursive: true });
  const bindgenRes = spawnSync(
    'wasm-bindgen',
    [
      '--target',
      'web',
      '--out-dir',
      'target/wasm-shipped-debug',
      'target/wasm32-unknown-unknown/debug/lighttracker_wasm.wasm',
    ],
    { cwd: repoRoot, encoding: 'utf8' },
  );
  if (bindgenRes.status !== 0) {
    throw new Error(`wasm-bindgen debug failed (${String(bindgenRes.status)}):\n${bindgenRes.stderr}`);
  }
  return debugDir;
}

function runDigestLinesCommand(
  build: TargetBuildId,
  command: string,
  args: readonly string[],
  repoRoot: string,
): readonly string[] {
  const res = spawnSync(command, [...args], {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  if (res.status !== 0) {
    throw new Error(`${build} digest runner failed (${String(res.status)}):\n${res.stdout}\n${res.stderr}`);
  }
  return res.stdout
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

export function runCrossTargetBitIdentityCheck(
  options: CrossTargetBitIdentityOptions,
): CrossTargetBitIdentityResult {
  const { repoRoot, minWalks } = options;
  ensureCorpusAndWalks(repoRoot);

  const debugNativeBin = ensureStagedTestBinary(repoRoot, 'cross_target_digests', [], 'cross_target_digests-debug');
  const releaseNativeBin = ensureStagedTestBinary(
    repoRoot,
    'cross_target_digests',
    ['--release'],
    'cross_target_digests-release',
  );
  ensureDebugShippedWasm(repoRoot);
  assertWasmBuildFresh();

  const builds: readonly TargetBuildId[] = ['x86_64-debug', 'x86_64-release', 'wasm32-debug', 'wasm32-release'];
  const outputs: Readonly<Record<TargetBuildId, readonly string[]>> = {
    'x86_64-debug': runDigestLinesCommand('x86_64-debug', debugNativeBin, [], repoRoot),
    'x86_64-release': runDigestLinesCommand('x86_64-release', releaseNativeBin, [], repoRoot),
    'wasm32-debug': runDigestLinesCommand(
      'wasm32-debug',
      process.execPath,
      [WASM_DIGESTS_RUNNER, 'debug', repoRoot],
      repoRoot,
    ),
    'wasm32-release': runDigestLinesCommand(
      'wasm32-release',
      process.execPath,
      [WASM_DIGESTS_RUNNER, 'release', repoRoot],
      repoRoot,
    ),
  };

  const canonicalLines = outputs['x86_64-debug'];
  const mismatches: string[] = [];

  for (const build of builds.slice(1)) {
    const other = outputs[build];
    if (other.length !== canonicalLines.length) {
      mismatches.push(
        `${build}: line count differed (expected ${canonicalLines.length}, got ${other.length})`,
      );
    }
    const len = Math.min(canonicalLines.length, other.length);
    for (let i = 0; i < len; i++) {
      if (other[i] !== canonicalLines[i]) {
        mismatches.push(`${build} line ${i}: expected '${canonicalLines[i] ?? ''}', got '${other[i] ?? ''}'`);
      }
    }
  }

  let corpusCount = 0;
  let walkCount = 0;
  for (const line of canonicalLines) {
    if (line.startsWith('corpus ')) corpusCount += 1;
    else if (line.startsWith('walk ')) walkCount += 1;
  }
  if (walkCount < minWalks) {
    mismatches.push(`expected >= ${minWalks} walk digests, got ${walkCount}`);
  }

  return {
    builds,
    corpusCount,
    walkCount,
    canonicalLines,
    mismatches,
  };
}

export async function verifyShippedCrateSurface(
  options: VerifyShippedCrateSurfaceOptions,
): Promise<ShippedCrateSurfaceResult> {
  const { repoRoot } = options;

  const treeRes = spawnSync(
    'cargo',
    [
      'tree',
      '--locked',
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
    { cwd: repoRoot, encoding: 'utf8' },
  );
  if (treeRes.status !== 0) {
    throw new Error(`cargo tree failed (${String(treeRes.status)}):\n${treeRes.stderr}`);
  }
  const engineLines = treeRes.stdout
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.startsWith('lighttracker-engine '));
  if (engineLines.length === 0) {
    throw new Error(`lighttracker-engine missing from cargo tree:\n${treeRes.stdout}`);
  }
  let engineFeaturesInShippedWasm = '';
  for (const line of engineLines) {
    const featMatch = /\[([^\]]*)\]$/.exec(line);
    if (featMatch === null) {
      throw new Error(`unexpected cargo tree line: ${line}`);
    }
    const feat = (featMatch[1] ?? '').trim();
    if (feat.length > 0) {
      engineFeaturesInShippedWasm = feat;
      break;
    }
  }

  const shippedModule = await loadShippedWasmModule();
  const shippedWasmExports = WebAssembly.Module.exports(shippedModule)
    .map((entry) => entry.name)
    .sort();
  const keptShippedExports = readFileSync(join(repoRoot, 'crates/lighttracker-wasm/shipped-exports.txt'), 'utf8')
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);

  return {
    engineFeaturesInShippedWasm,
    shippedWasmExports,
    keptShippedExports,
  };
}
