import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { performance } from 'node:perf_hooks';
import { fileURLToPath } from 'node:url';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const PINNED_RUST_VERSION = '1.97.0';
const PINNED_CARGO_DENY_VERSION = '0.22.0';
const PINNED_WASM_BINDGEN_VERSION = '0.2.130';
const PINNED_CBINDGEN_VERSION = '0.29.4';
const C_NATIVE_STATIC_LIBS = ['-lgcc_s', '-lutil', '-lrt', '-lpthread', '-lm', '-ldl', '-lc'] as const;
const REQUIRED_TARGETS = ['wasm32v1-none', 'wasm32-unknown-unknown', 'x86_64-pc-windows-gnu'] as const;
const SKIPPED_SCAN_DIRS = new Set(['.git', 'node_modules', 'target', 'dist', '.astro']);

function fail(message: string): never {
  process.stderr.write(`rust-gate: ${message}\n`);
  process.exit(1);
}

function captureCommand(command: string, args: readonly string[]): {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly missingBinary: boolean;
} {
  const result = spawnSync(command, [...args], {
    cwd: REPO_ROOT,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const missingBinary = result.error !== undefined && 'code' in result.error && result.error.code === 'ENOENT';
  return {
    status: result.status,
    stdout: result.stdout,
    stderr: result.stderr,
    missingBinary,
  };
}

function runInherited(command: string, args: readonly string[]): void {
  runInheritedWithEnv(command, args, {});
}

function runInheritedWithEnv(
  command: string,
  args: readonly string[],
  extraEnv: Readonly<Record<string, string>>,
): void {
  const label = `${command} ${args.join(' ')}`;
  process.stderr.write(`rust-gate: running ${label}\n`);
  const result = spawnSync(command, [...args], {
    cwd: REPO_ROOT,
    env: { ...process.env, ...extraEnv },
    stdio: ['ignore', 'inherit', 'inherit'],
  });
  if (result.error !== undefined) {
    fail(`failed to launch '${label}': ${result.error.message}`);
  }
  if (result.status !== 0) {
    fail(`'${label}' exited with status ${String(result.status)}`);
  }
}

function runGtkWindowWalkUnderXvfb(walkBin: string, screenshotDir: string): void {
  mkdirSync(screenshotDir, { recursive: true });
  const script = [
    'set -eu',
    'LOG_DIR=$(mktemp -d)',
    'DISPLAY_NUM=95',
    'while [ -e "/tmp/.X${DISPLAY_NUM}-lock" ]; do DISPLAY_NUM=$((DISPLAY_NUM + 1)); done',
    'Xvfb ":${DISPLAY_NUM}" -screen 0 1280x960x24 -nolisten tcp >"$LOG_DIR/xvfb.log" 2>&1 &',
    'XVFB_PID=$!',
    'trap "kill $XVFB_PID 2>/dev/null || true; wait $XVFB_PID 2>/dev/null || true; rm -rf $LOG_DIR" EXIT',
    'sleep 1',
    'DISPLAY=":${DISPLAY_NUM}" GDK_BACKEND=x11 GSK_RENDERER=cairo GTK_A11Y=atspi dbus-run-session -- bash -ceu \'',
    '  LAUNCHER=/usr/libexec/at-spi-bus-launcher',
    '  [ -x "$LAUNCHER" ] || LAUNCHER=/usr/lib/at-spi2-core/at-spi-bus-launcher',
    '  "$LAUNCHER" --launch-immediately >"$3/atspi.log" 2>&1 &',
    '  ATSPI_PID=$!',
    '  trap "kill $ATSPI_PID 2>/dev/null || true; wait $ATSPI_PID 2>/dev/null || true" EXIT',
    '  sleep 1',
    '  LIGHTTRACKER_GTK_SCREENSHOT_DIR="$1" "$2"',
    '\' _ "$1" "$2" "$LOG_DIR"',
  ].join('\n');
  runInherited('bash', ['-ceu', script, '_', screenshotDir, walkBin]);
}

function stripTomlComment(line: string): string {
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

function extractTomlSection(content: string, header: string): string | undefined {
  const lines = content.replaceAll('\r\n', '\n').split('\n');
  const collected: string[] = [];
  let inSection = false;
  for (const line of lines) {
    const trimmed = stripTomlComment(line).trim();
    if (inSection) {
      if (trimmed.startsWith('[')) break;
      collected.push(trimmed);
    } else if (trimmed === header) {
      inSection = true;
    }
  }
  return inSection ? collected.join('\n') : undefined;
}

function hasTomlSetting(section: string, key: string, value: string): boolean {
  for (const clean of section.split('\n')) {
    const eqIndex = clean.indexOf('=');
    if (eqIndex < 0) continue;
    const lhs = clean.slice(0, eqIndex).trim();
    const rhs = clean.slice(eqIndex + 1).trim();
    if (lhs === key && rhs === value) return true;
  }
  return false;
}

function checkNoClippyTomlAnywhere(dir: string, relPrefix: string): void {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const relPath = relPrefix.length === 0 ? entry.name : `${relPrefix}/${entry.name}`;
    if (entry.isDirectory()) {
      if (SKIPPED_SCAN_DIRS.has(entry.name)) continue;
      checkNoClippyTomlAnywhere(join(dir, entry.name), relPath);
    } else if (entry.name === 'clippy.toml' || entry.name === '.clippy.toml') {
      fail(`clippy.toml is forbidden (${relPath}); configure workspace lints in root Cargo.toml only`);
    }
  }
}

function checkNoDisabledOverflowChecks(tomlText: string, sourceLabel: string): void {
  const stripped = tomlText
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => stripTomlComment(line))
    .join('\n');

  for (const match of stripped.matchAll(/(?:^|[\s,{.])overflow-checks\s*=\s*([^\s,}]+)/gm)) {
    const rhs = (match[1] ?? '').trim();
    if (rhs !== 'true') {
      fail(`overflow-checks must remain true across all profiles (${sourceLabel} sets overflow-checks = ${rhs})`);
    }
  }
  if (/overflow-checks\s*=\s*(?:no|false|off|0)\b/i.test(stripped)) {
    fail(`${sourceLabel} must not disable overflow-checks via rustflags`);
  }
}

function checkInstalledTools(): void {
  const escapedVersion = PINNED_RUST_VERSION.replaceAll('.', '\\.');
  const rustcPattern = new RegExp(`^rustc ${escapedVersion} \\(`);
  const cargoPattern = new RegExp(`^cargo ${escapedVersion} \\(`);

  const rustc = captureCommand('rustc', ['--version']);
  if (rustc.missingBinary || rustc.status !== 0) {
    fail(
      `missing required tool 'rustc' (install Rust ${PINNED_RUST_VERSION} as pinned in rust-toolchain.toml). ${rustc.stderr.trim()}`,
    );
  }
  if (!rustcPattern.test(rustc.stdout.trim())) {
    fail(`expected exact rustc ${PINNED_RUST_VERSION}, got '${rustc.stdout.trim()}'`);
  }

  const cargo = captureCommand('cargo', ['--version']);
  if (cargo.missingBinary || cargo.status !== 0) {
    fail(`missing required tool 'cargo' (install Rust ${PINNED_RUST_VERSION}). ${cargo.stderr.trim()}`);
  }
  if (!cargoPattern.test(cargo.stdout.trim())) {
    fail(`expected exact cargo ${PINNED_RUST_VERSION}, got '${cargo.stdout.trim()}'`);
  }

  const rustfmt = captureCommand('cargo', ['fmt', '--version']);
  if (rustfmt.missingBinary || rustfmt.status !== 0) {
    fail(`missing required Rust component 'rustfmt' (install with 'rustup component add rustfmt'). ${rustfmt.stderr.trim()}`);
  }

  const clippy = captureCommand('cargo', ['clippy', '--version']);
  if (clippy.missingBinary || clippy.status !== 0) {
    fail(`missing required Rust component 'clippy' (install with 'rustup component add clippy'). ${clippy.stderr.trim()}`);
  }

  const targets = captureCommand('rustup', ['target', 'list', '--installed']);
  if (targets.missingBinary || targets.status !== 0) {
    fail(
      `missing required tool 'rustup' to verify installed Rust targets (${REQUIRED_TARGETS.join(', ')}). ${targets.stderr.trim()}`,
    );
  }
  const installedTargets = new Set(
    targets.stdout
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0),
  );
  for (const requiredTarget of REQUIRED_TARGETS) {
    if (!installedTargets.has(requiredTarget)) {
      fail(
        `missing required Rust target '${requiredTarget}' (install with 'rustup target add ${REQUIRED_TARGETS.join(' ')}')`,
      );
    }
  }

  const cargoDenyDirect = captureCommand('cargo-deny', ['--version']);
  if (cargoDenyDirect.missingBinary || cargoDenyDirect.status !== 0) {
    fail(
      `missing required tool 'cargo-deny' on PATH (install with 'cargo install cargo-deny --version ${PINNED_CARGO_DENY_VERSION} --locked')`,
    );
  }
  if (cargoDenyDirect.stdout.trim() !== `cargo-deny ${PINNED_CARGO_DENY_VERSION}`) {
    fail(`expected 'cargo-deny ${PINNED_CARGO_DENY_VERSION}', got '${cargoDenyDirect.stdout.trim()}'`);
  }

  const wasmBindgen = captureCommand('wasm-bindgen', ['--version']);
  if (wasmBindgen.missingBinary || wasmBindgen.status !== 0) {
    fail(
      `missing required tool 'wasm-bindgen' on PATH (install with 'cargo install wasm-bindgen-cli --version ${PINNED_WASM_BINDGEN_VERSION} --locked')`,
    );
  }
  if (wasmBindgen.stdout.trim() !== `wasm-bindgen ${PINNED_WASM_BINDGEN_VERSION}`) {
    fail(`expected 'wasm-bindgen ${PINNED_WASM_BINDGEN_VERSION}', got '${wasmBindgen.stdout.trim()}'`);
  }

  const cbindgen = captureCommand('cbindgen', ['--version']);
  if (cbindgen.missingBinary || cbindgen.status !== 0) {
    fail(
      `missing required tool 'cbindgen' on PATH (install with 'cargo install cbindgen --version ${PINNED_CBINDGEN_VERSION} --locked')`,
    );
  }
  if (cbindgen.stdout.trim() !== `cbindgen ${PINNED_CBINDGEN_VERSION}`) {
    fail(`expected 'cbindgen ${PINNED_CBINDGEN_VERSION}', got '${cbindgen.stdout.trim()}'`);
  }

  for (const nativeTool of ['cc', 'c++', 'nm'] as const) {
    const probe = captureCommand(nativeTool, ['--version']);
    if (probe.missingBinary || probe.status !== 0) {
      fail(`missing required tool '${nativeTool}' on PATH. ${probe.stderr.trim()}`);
    }
  }
}

function checkManifestLocks(): void {
  const cargoTomlPath = join(REPO_ROOT, 'Cargo.toml');
  if (!existsSync(cargoTomlPath)) {
    fail('missing root Cargo.toml');
  }
  checkNoClippyTomlAnywhere(REPO_ROOT, '');

  const cargoToml = readFileSync(cargoTomlPath, 'utf8');
  const releaseSection = extractTomlSection(cargoToml, '[profile.release]');
  if (releaseSection === undefined || !hasTomlSetting(releaseSection, 'overflow-checks', 'true')) {
    fail('[profile.release] in Cargo.toml must set overflow-checks = true');
  }
  checkNoDisabledOverflowChecks(cargoToml, 'Cargo.toml');

  for (const cargoConfigRel of ['.cargo/config.toml', '.cargo/config']) {
    const cargoConfigPath = join(REPO_ROOT, cargoConfigRel);
    if (existsSync(cargoConfigPath)) {
      checkNoDisabledOverflowChecks(readFileSync(cargoConfigPath, 'utf8'), cargoConfigRel);
    }
  }
}

function runCargoDeny(): void {
  process.stderr.write('rust-gate: running cargo deny --locked check\n');
  const full = captureCommand('cargo', ['deny', '--locked', 'check']);
  if (full.stdout.length > 0) process.stdout.write(full.stdout);
  if (full.stderr.length > 0) process.stderr.write(full.stderr);
  if (full.status === 0) return;

  const combined = `${full.stdout}\n${full.stderr}`;
  const networkFetchFailure =
    /failed to (?:fetch|clone) advisory database|unable to fetch advisory database|error fetching advisory db/i.test(
      combined,
    );
  if (networkFetchFailure) {
    process.stderr.write(
      'rust-gate: advisory database fetch over the network failed; running cargo deny --locked check bans licenses sources\n',
    );
    runInherited('cargo', ['deny', '--locked', 'check', 'bans', 'licenses', 'sources']);
    return;
  }
  fail(`'cargo deny --locked check' exited with status ${String(full.status)}`);
}

function checkEnginePurityAndDependencies(): void {
  const engineToml = join(REPO_ROOT, 'crates/lighttracker-engine/Cargo.toml');
  if (!existsSync(engineToml)) {
    fail('missing crates/lighttracker-engine/Cargo.toml');
  }

  runInherited('cargo', [
    'build',
    '--locked',
    '-p',
    'lighttracker-engine',
    '--target',
    'wasm32v1-none',
    '--all-features',
  ]);

  const tree = captureCommand('cargo', [
    'tree',
    '--locked',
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
  if (tree.status !== 0) {
    fail(`'cargo tree -p lighttracker-engine' exited with status ${String(tree.status)}: ${tree.stderr.trim()}`);
  }
  const actual = [
    ...new Set(
      tree.stdout
        .replaceAll('\r\n', '\n')
        .split('\n')
        .map((line) => (line.split(' (')[0] ?? '').trim())
        .filter((line) => line.length > 0),
    ),
  ].sort();

  const depsPath = join(REPO_ROOT, 'crates/lighttracker-engine/dependencies.txt');
  if (!existsSync(depsPath)) {
    fail('missing crates/lighttracker-engine/dependencies.txt');
  }
  const expected = readFileSync(depsPath, 'utf8')
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);

  if (actual.join('\n') !== expected.join('\n')) {
    fail(
      `lighttracker-engine normal dependency list mismatch:\n  expected: ${expected.join(', ')}\n  actual:   ${actual.join(', ')}`,
    );
  }
}

function buildTestBinaryAndStage(
  packageName: string,
  testName: string,
  profileArgs: readonly string[],
  stagedName: string,
): void {
  const args = [
    'test',
    '--locked',
    '-p',
    packageName,
    '--test',
    testName,
    ...profileArgs,
    '--no-run',
    '--message-format=json',
  ];
  const res = captureCommand('cargo', args);
  if (res.status !== 0) {
    fail(`'cargo ${args.join(' ')}' exited with status ${String(res.status)}:\n${res.stdout}\n${res.stderr}`);
  }
  let executable: string | undefined;
  for (const line of res.stdout.split('\n')) {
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
    fail(`could not locate compiled test binary for '${testName}' (${profileArgs.join(' ') || 'debug'})`);
  }
  const verifyDir = join(REPO_ROOT, 'target/verify-bins');
  mkdirSync(verifyDir, { recursive: true });
  const dst = join(verifyDir, stagedName);
  copyFileSync(executable, dst);
  chmodSync(dst, 0o755);
}

function buildBinAndStage(
  packageName: string,
  binName: string,
  extraArgs: readonly string[],
  stagedName: string,
): void {
  const args = ['build', '--locked', '-p', packageName, '--bin', binName, ...extraArgs, '--message-format=json'];
  const res = captureCommand('cargo', args);
  if (res.status !== 0) {
    fail(`'cargo ${args.join(' ')}' exited with status ${String(res.status)}:\n${res.stdout}\n${res.stderr}`);
  }
  let executable: string | undefined;
  for (const line of res.stdout.split('\n')) {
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
      parsed.target.name === binName &&
      'kind' in parsed.target &&
      Array.isArray(parsed.target.kind) &&
      parsed.target.kind.includes('bin') &&
      'executable' in parsed &&
      typeof parsed.executable === 'string'
    ) {
      executable = parsed.executable;
    }
  }
  if (executable === undefined || !existsSync(executable)) {
    fail(`could not locate compiled binary '${binName}' (${extraArgs.join(' ') || 'debug'})`);
  }
  const verifyDir = join(REPO_ROOT, 'target/verify-bins');
  mkdirSync(verifyDir, { recursive: true });
  const dst = join(verifyDir, stagedName);
  copyFileSync(executable, dst);
  chmodSync(dst, 0o755);
}

function buildAndStageCLibraryAndPrograms(): void {
  const verifyDir = join(REPO_ROOT, 'target/verify-bins');
  mkdirSync(verifyDir, { recursive: true });

  // Clean lighttracker-c so cargo -v always emits live rustc flags.
  runInherited('cargo', ['clean', '-p', 'lighttracker-c', '--profile', 'library']);
  const shippedArgs = [
    'rustc',
    '--locked',
    '--profile',
    'library',
    '-p',
    'lighttracker-c',
    '--crate-type',
    'staticlib,cdylib',
    '-v',
  ];
  process.stderr.write(`rust-gate: running cargo ${shippedArgs.join(' ')}\n`);
  const t0 = performance.now();
  const shippedRes = captureCommand('cargo', shippedArgs);
  const elapsedMs = Math.round(performance.now() - t0);
  if (shippedRes.stdout.length > 0) process.stdout.write(shippedRes.stdout);
  if (shippedRes.stderr.length > 0) process.stderr.write(shippedRes.stderr);
  if (shippedRes.status !== 0) {
    fail(`'cargo ${shippedArgs.join(' ')}' exited with status ${String(shippedRes.status)}`);
  }

  const rustcLine = shippedRes.stderr
    .replaceAll('\r\n', '\n')
    .split('\n')
    .map((line) => line.trim())
    .find((line) => line.startsWith('Running ') && line.includes('--crate-name lighttracker_c'));
  if (rustcLine === undefined) {
    fail('could not find shipped lighttracker_c rustc invocation in cargo -v stderr');
  }
  if (!/-C lto(?:\b|=)/.test(rustcLine)) {
    fail(`shipped lighttracker-c build missing -C lto:\n${rustcLine}`);
  }
  if (!rustcLine.includes('-C overflow-checks=on')) {
    fail(`shipped lighttracker-c build missing -C overflow-checks=on:\n${rustcLine}`);
  }
  if (rustcLine.includes('-C panic=abort')) {
    fail(`shipped lighttracker-c build must not set -C panic=abort:\n${rustcLine}`);
  }

  const shippedStatic = join(REPO_ROOT, 'target/library/liblighttracker_c.a');
  const shippedShared = join(REPO_ROOT, 'target/library/liblighttracker_c.so');
  if (!existsSync(shippedStatic) || !existsSync(shippedShared)) {
    fail('missing shipped liblighttracker_c.a or liblighttracker_c.so in target/library');
  }
  const stagedStatic = join(verifyDir, 'liblighttracker_c.a');
  const stagedShared = join(verifyDir, 'liblighttracker_c.so');
  copyFileSync(shippedStatic, stagedStatic);
  copyFileSync(shippedShared, stagedShared);
  chmodSync(stagedShared, 0o755);

  const staticBytes = statSync(stagedStatic).size;
  const sharedBytes = statSync(stagedShared).size;
  writeFileSync(
    join(verifyDir, 'lighttracker-c-build-flags.txt'),
    [
      `rustc_cmd=${rustcLine}`,
      `staticlib_bytes=${String(staticBytes)}`,
      `cdylib_bytes=${String(sharedBytes)}`,
      `elapsed_ms=${String(elapsedMs)}`,
    ].join('\n') + '\n',
    'utf8',
  );
  process.stderr.write(
    `rust-gate: staged shipped C library (static=${String(staticBytes)}B, shared=${String(sharedBytes)}B, ${String(elapsedMs)}ms)\n`,
  );

  runInherited('cargo', [
    'rustc',
    '--locked',
    '--profile',
    'library',
    '-p',
    'lighttracker-c',
    '--features',
    'test-fault',
    '--crate-type',
    'staticlib,cdylib',
    '--target-dir',
    'target/c-fault-build',
  ]);
  const stagedFaultStatic = join(verifyDir, 'liblighttracker_c_fault.a');
  const stagedFaultShared = join(verifyDir, 'liblighttracker_c_fault.so');
  copyFileSync(join(REPO_ROOT, 'target/c-fault-build/library/liblighttracker_c.a'), stagedFaultStatic);
  copyFileSync(join(REPO_ROOT, 'target/c-fault-build/library/liblighttracker_c.so'), stagedFaultShared);
  chmodSync(stagedFaultShared, 0o755);

  runInherited('cargo', [
    'rustc',
    '--locked',
    '--profile',
    'library',
    '-p',
    'lighttracker-c',
    '--features',
    'test-overflow',
    '--crate-type',
    'staticlib',
    '--target-dir',
    'target/c-overflow-build',
  ]);
  const stagedOverflowStatic = join(verifyDir, 'liblighttracker_c_overflow.a');
  copyFileSync(join(REPO_ROOT, 'target/c-overflow-build/library/liblighttracker_c.a'), stagedOverflowStatic);

  const includeFlag = `-I${join(REPO_ROOT, 'crates/lighttracker-c/include')}`;
  const standinSrc = join(REPO_ROOT, 'crates/lighttracker-c/examples/standin.c');
  const harnessSrc = join(REPO_ROOT, 'crates/lighttracker-c/tests/c_harness.c');
  const cppSmokeSrc = join(REPO_ROOT, 'crates/lighttracker-c/tests/cpp_smoke.cpp');
  const rpathFlag = '-Wl,-rpath,$ORIGIN';

  runInherited('cc', [
    '-std=c99',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    includeFlag,
    standinSrc,
    stagedStatic,
    ...C_NATIVE_STATIC_LIBS,
    '-o',
    join(verifyDir, 'standin-static'),
  ]);
  runInherited('cc', [
    '-std=c99',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    includeFlag,
    standinSrc,
    `-L${verifyDir}`,
    '-llighttracker_c',
    rpathFlag,
    '-o',
    join(verifyDir, 'standin-shared'),
  ]);

  runInherited('cc', [
    '-std=c99',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    '-pthread',
    includeFlag,
    harnessSrc,
    stagedStatic,
    ...C_NATIVE_STATIC_LIBS,
    '-o',
    join(verifyDir, 'c-harness-static'),
  ]);
  runInherited('cc', [
    '-std=c99',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    '-pthread',
    includeFlag,
    harnessSrc,
    `-L${verifyDir}`,
    '-llighttracker_c',
    rpathFlag,
    '-o',
    join(verifyDir, 'c-harness-shared'),
  ]);
  runInherited('cc', [
    '-std=c99',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    '-pthread',
    includeFlag,
    harnessSrc,
    stagedFaultStatic,
    ...C_NATIVE_STATIC_LIBS,
    '-o',
    join(verifyDir, 'c-harness-fault'),
  ]);
  runInherited('cc', [
    '-std=c99',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    '-pthread',
    includeFlag,
    harnessSrc,
    stagedOverflowStatic,
    ...C_NATIVE_STATIC_LIBS,
    '-o',
    join(verifyDir, 'c-harness-overflow'),
  ]);

  runInherited('c++', [
    '-std=c++17',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    includeFlag,
    cppSmokeSrc,
    stagedStatic,
    ...C_NATIVE_STATIC_LIBS,
    '-o',
    join(verifyDir, 'cpp-smoke-static'),
  ]);
  runInherited('c++', [
    '-std=c++17',
    '-Wall',
    '-Wextra',
    '-Wpedantic',
    '-Werror',
    includeFlag,
    cppSmokeSrc,
    `-L${verifyDir}`,
    '-llighttracker_c',
    rpathFlag,
    '-o',
    join(verifyDir, 'cpp-smoke-shared'),
  ]);
}

checkInstalledTools();
checkManifestLocks();
runInherited('cargo', ['fmt', '--check']);
runInherited('cargo', ['clippy', '--locked', '--workspace', '--all-targets', '--', '-D', 'warnings']);
runInherited('cargo', ['clippy', '--locked', '--workspace', '--all-targets', '--all-features', '--', '-D', 'warnings']);
checkEnginePurityAndDependencies();
runInherited('cargo', ['build', '--locked', '-p', 'lighttracker-wav', '--target', 'wasm32v1-none']);
runInherited(process.execPath, ['scripts/build-wasm-shipped.ts']);
runInherited('cargo', [
  'run',
  '--locked',
  '-p',
  'lighttracker-fixtures',
  '--profile',
  'program',
  '--',
  'all',
  'target',
]);
runInherited(process.execPath, ['test/support/worklet-parity-oracle.ts']);
runInherited('cargo', ['test', '--locked', '--workspace', '--lib', '--bins']);
runInherited('cargo', ['test', '--locked', '--workspace', '--lib', '--bins', '--all-features']);
runInherited('cargo', ['test', '--locked', '--workspace', '--exclude', 'lighttracker-gtk', '--profile', 'program']);
runInherited('cargo', [
  'test',
  '--locked',
  '--workspace',
  '--exclude',
  'lighttracker-gtk',
  '--profile',
  'program',
  '--all-features',
]);
// Verify VORBIS=0 build matches data/without-vorbis.sed surface.
runInherited('cargo', [
  'test',
  '--locked',
  '--no-default-features',
  '-p',
  'lighttracker-cli',
  '--profile',
  'program',
  '--test',
  'golden_and_surfaces',
  '--test',
  'info_messages_and_songs',
]);
// Cross-clippy links nothing, so PKG_CONFIG_ALLOW_CROSS=1 lets host GTK headers stand in for MSYS2.
runInheritedWithEnv(
  'cargo',
  [
    'clippy',
    '--locked',
    '--target',
    'x86_64-pc-windows-gnu',
    '--target-dir',
    'target/windows-check',
    '-p',
    'lighttracker-engine',
    '-p',
    'lighttracker-transport',
    '-p',
    'lighttracker-app',
    '-p',
    'lighttracker-wav',
    '-p',
    'lighttracker-encoders',
    '-p',
    'lighttracker-cli-core',
    '-p',
    'lighttracker-cli',
    '-p',
    'lighttracker-gtk',
    '-p',
    'lighttracker-c',
    '--all-features',
    '--',
    '-D',
    'warnings',
  ],
  { PKG_CONFIG_ALLOW_CROSS: '1' },
);
buildTestBinaryAndStage(
  'lighttracker-engine',
  'impulse_audio_zero_alloc',
  ['--profile', 'program', '--features', 'test-api'],
  'impulse_audio_zero_alloc',
);
runInherited(join(REPO_ROOT, 'target/verify-bins/impulse_audio_zero_alloc'), []);
buildTestBinaryAndStage('lighttracker-engine', 'cross_target_digests', [], 'cross_target_digests-debug');
buildTestBinaryAndStage('lighttracker-engine', 'cross_target_digests', ['--release'], 'cross_target_digests-release');
buildTestBinaryAndStage('lighttracker-cli-core', 'wav_parity', ['--profile', 'program'], 'wav_parity');
buildTestBinaryAndStage(
  'lighttracker-cli-core',
  'audio_callback_zero_alloc',
  ['--profile', 'program'],
  'audio_callback_zero_alloc',
);
buildTestBinaryAndStage('lighttracker-transport', 'worklet_parity', ['--profile', 'program'], 'worklet_parity');
buildTestBinaryAndStage(
  'lighttracker-transport',
  'transport_audio_proofs',
  ['--profile', 'program'],
  'transport_audio_proofs',
);
buildBinAndStage('lighttracker-cli', 'lighttracker', ['--profile', 'program'], 'lighttracker');
buildBinAndStage(
  'lighttracker-cli',
  'lighttracker',
  ['--profile', 'program', '--features', 'test-hooks'],
  'lighttracker-test-hooks',
);
buildBinAndStage('lighttracker-gtk', 'lighttracker-gtk', ['--profile', 'program'], 'lighttracker-gtk');
buildTestBinaryAndStage(
  'lighttracker-gtk',
  'desktop_integration',
  ['--profile', 'program'],
  'gtk_desktop_integration',
);
buildTestBinaryAndStage('lighttracker-gtk', 'starvation_probe', ['--profile', 'program'], 'gtk_starvation_probe');
buildTestBinaryAndStage('lighttracker-gtk', 'gtk_window_walk', ['--profile', 'program'], 'gtk_window_walk');
buildTestBinaryAndStage('lighttracker-gtk', 'four_way_player', ['--profile', 'program'], 'gtk_four_way_player');
runInheritedWithEnv(join(REPO_ROOT, 'target/verify-bins/gtk_desktop_integration'), [], {
  LIGHTTRACKER_GTK_BIN: join(REPO_ROOT, 'target/verify-bins/lighttracker-gtk'),
  LIGHTTRACKER_CLI_BIN: join(REPO_ROOT, 'target/verify-bins/lighttracker'),
});
runInherited(join(REPO_ROOT, 'target/verify-bins/gtk_starvation_probe'), []);
runGtkWindowWalkUnderXvfb(
  join(REPO_ROOT, 'target/verify-bins/gtk_window_walk'),
  join(REPO_ROOT, 'target/gtk-screenshots'),
);
buildAndStageCLibraryAndPrograms();
runCargoDeny();
