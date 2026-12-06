import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createShippedWasmHost, type ShippedWasmHost } from '../../web/src/lib/wasm-host.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '../..');

const SHIPPED_WASM_BINARY_PATH = join(REPO_ROOT, 'target/wasm-shipped/lighttracker_wasm_bg.wasm');
const SHIPPED_WASM_GLUE_PATH = join(REPO_ROOT, 'target/wasm-shipped/lighttracker_wasm.js');

const BUILT_ARTIFACT_PATHS = [SHIPPED_WASM_BINARY_PATH, SHIPPED_WASM_GLUE_PATH] as const;

const REQUIRED_ROOT_INPUT_REL_PATHS = [
  'Cargo.toml',
  'Cargo.lock',
  'rust-toolchain.toml',
  'deny.toml',
  'scripts/build-wasm-shipped.ts',
  'crates/lighttracker-wasm/shipped-exports.txt',
  'crates/lighttracker-wasm/shipped-imports.txt',
] as const;

const OPTIONAL_CARGO_CONFIG_REL_PATHS = ['.cargo/config.toml', '.cargo/config'] as const;

function collectRustSourcePaths(): readonly string[] {
  const paths: string[] = [];
  for (const rel of REQUIRED_ROOT_INPUT_REL_PATHS) {
    const absPath = join(REPO_ROOT, rel);
    if (!existsSync(absPath)) {
      throw new Error(`Missing required Rust workspace input '${absPath}'`);
    }
    paths.push(absPath);
  }
  for (const rel of OPTIONAL_CARGO_CONFIG_REL_PATHS) {
    const absPath = join(REPO_ROOT, rel);
    if (existsSync(absPath)) {
      paths.push(absPath);
    }
  }

  const cratesDir = join(REPO_ROOT, 'crates');
  if (!existsSync(cratesDir)) {
    throw new Error(`Missing Rust crates directory '${cratesDir}'`);
  }
  let rustSourceCount = 0;
  for (const rel of readdirSync(cratesDir, { recursive: true, encoding: 'utf8' })) {
    const absPath = join(cratesDir, rel);
    const stat = statSync(absPath, { throwIfNoEntry: false });
    if (stat === undefined || !stat.isFile()) continue;
    if (extname(rel) === '.rs') rustSourceCount += 1;
    paths.push(absPath);
  }
  if (rustSourceCount === 0) {
    throw new Error(`No Rust .rs source files found under '${cratesDir}'`);
  }
  return paths;
}

export function assertWasmBuildFresh(overrideNewestSourceMtimeMs?: number): void {
  for (const artifactPath of BUILT_ARTIFACT_PATHS) {
    if (!existsSync(artifactPath)) {
      throw new Error(
        `Missing shipped WebAssembly artifact '${artifactPath}'; rebuild with 'node scripts/build-wasm-shipped.ts'`,
      );
    }
  }

  let oldestArtifactMtimeMs = Number.POSITIVE_INFINITY;
  for (const artifactPath of BUILT_ARTIFACT_PATHS) {
    const mtimeMs = statSync(artifactPath).mtimeMs;
    if (mtimeMs < oldestArtifactMtimeMs) oldestArtifactMtimeMs = mtimeMs;
  }

  let actualNewestSourceMtimeMs = 0;
  for (const sourcePath of collectRustSourcePaths()) {
    const mtimeMs = statSync(sourcePath).mtimeMs;
    if (mtimeMs > actualNewestSourceMtimeMs) actualNewestSourceMtimeMs = mtimeMs;
  }

  const newestSourceMtimeMs =
    overrideNewestSourceMtimeMs === undefined
      ? actualNewestSourceMtimeMs
      : Math.max(actualNewestSourceMtimeMs, overrideNewestSourceMtimeMs);

  if (newestSourceMtimeMs > oldestArtifactMtimeMs) {
    throw new Error(
      'Shipped WebAssembly build artifacts are stale (older than Rust sources); rebuild with scripts/build-wasm-shipped.ts',
    );
  }
}

let compiledShippedPromise: Promise<WebAssembly.Module> | undefined;
let cachedShippedModuleSync: WebAssembly.Module | undefined;
let sharedShippedHost: ShippedWasmHost | undefined;

export async function loadShippedWasmModule(): Promise<WebAssembly.Module> {
  assertWasmBuildFresh();
  if (compiledShippedPromise !== undefined) return await compiledShippedPromise;

  const bytes = readFileSync(SHIPPED_WASM_BINARY_PATH);
  const promise = WebAssembly.compile(bytes);
  compiledShippedPromise = promise;
  try {
    return await promise;
  } catch (error: unknown) {
    compiledShippedPromise = undefined;
    throw error;
  }
}

export function loadShippedWasmModuleSync(): WebAssembly.Module {
  if (cachedShippedModuleSync !== undefined) return cachedShippedModuleSync;
  assertWasmBuildFresh();
  const module = new WebAssembly.Module(readFileSync(SHIPPED_WASM_BINARY_PATH));
  cachedShippedModuleSync = module;
  compiledShippedPromise = Promise.resolve(module);
  return module;
}

export function createNodeShippedHost(options?: { readonly cacheRenderViews: boolean }): ShippedWasmHost {
  return createShippedWasmHost(loadShippedWasmModuleSync(), options ?? { cacheRenderViews: false });
}

export function getShippedHost(): ShippedWasmHost {
  sharedShippedHost ??= createNodeShippedHost({ cacheRenderViews: false });
  return sharedShippedHost;
}
