import { createHash } from 'node:crypto';
import { existsSync, readFileSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { buildShippedWasm, fail, parseArgs, targetDirOf } from './build-wasm-shipped.ts';

const sha256File = (absPath: string): string => createHash('sha256').update(readFileSync(absPath)).digest('hex');

const cli = parseArgs(process.argv.slice(2));
const shippedWasmPath = join(targetDirOf(), 'wasm-shipped', 'lighttracker_wasm_bg.wasm');
if (!existsSync(shippedWasmPath)) buildShippedWasm({ outDir: undefined, offline: cli.offline, features: [] });
const shippedBeforeSha = sha256File(shippedWasmPath);
const trapWasmPath = buildShippedWasm({
  outDir: cli.outDir ?? join(targetDirOf(), 'wasm-trap-test'),
  offline: cli.offline,
  features: ['test-trap'],
});
const shippedAfterSha = sha256File(shippedWasmPath);
if (shippedAfterSha !== shippedBeforeSha) {
  fail(`target/wasm-shipped changed unexpectedly (${shippedBeforeSha} -> ${shippedAfterSha})`);
}
if (sha256File(trapWasmPath) === shippedAfterSha) {
  rmSync(dirname(trapWasmPath), { recursive: true, force: true });
  fail(`trap-test WebAssembly matched shipped SHA-256 ${shippedAfterSha}; test-trap hook was not compiled in`);
}
