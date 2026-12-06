import { spawnSync, type SpawnSyncReturns } from 'node:child_process';
import {
  existsSync,
  linkSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { EXPORT_BLOCK_FRAMES, renderSong } from '../../web/src/lib/export/render.ts';
import { CORPUS, specialFixtureBytes } from './corpus.ts';
import { DEFAULT_LISTENING, encoderOf } from './export.ts';
import { installStaged } from './staging.ts';
import { getShippedHost } from './wasm-host.ts';

const FORBIDDEN_NETWORK_CRATES = new Set([
  'reqwest',
  'ureq',
  'hyper',
  'hyper-util',
  'h2',
  'http',
  'http-body',
  'rustls',
  'native-tls',
  'openssl',
  'openssl-sys',
  'tokio',
  'async-std',
  'smol',
  'socket2',
  'mio',
  'curl',
  'curl-sys',
  'surf',
  'isahc',
  'attohttpc',
  'minreq',
  'tungstenite',
  'quinn',
]);

const TEST_HOOK_MARKERS = [
  'LIGHTTRACKER_TEST_',
  'LIGHTTRACKER_TEST_FORCE_PANIC',
  'LIGHTTRACKER_TEST_KILL_POINT',
  'LIGHTTRACKER_TEST_KILL_MARKER',
] as const;

export interface RepoRootOptions {
  readonly repoRoot: string;
}

export interface HandoverOptions {
  readonly repoRoot: string;
  readonly randomArgvCases: number;
}

export interface DependencyAndWritePathResult {
  readonly forbiddenNetworkDependencyHits: readonly string[];
  readonly unexpectedWriteOpenHits: readonly string[];
  readonly shippedBinaryHasNoTestHooks: boolean;
  readonly homeDirectoryUnchangedAfterRun: boolean;
}

export interface HandoverItemsAndOracleResult {
  readonly jsonOutputValidAndPipeClean: boolean;
  readonly terminalEscapesControlChars: boolean;
  readonly closedStdinNeverHangs: boolean;
  readonly didYouMeanAndReflexesVerified: boolean;
  readonly randomArgvChecked: number;
  readonly randomArgvPanics: number;
  readonly dryRunWorksOnEveryVerb: boolean;
  readonly allRegisteredDiagnosticsExercised: boolean;
  readonly unregisteredDiagnosticHits: readonly string[];
  readonly describeOraclePredictionsMatched: number;
  readonly describeOracleCases: number;
  readonly unmappedCodesNeverReturned: boolean;
  readonly noConfigAndNoByVerified: boolean;
  readonly stdinToStdoutFilterWorks: boolean;
  readonly jsonlFramingVerified: boolean;
}

export interface SignalsPipesPanicAndPlayResult {
  readonly closedPipeExitCode: number;
  readonly closedPipeStderrBytes: number;
  readonly sigintExitCode: number;
  readonly sigintLeftoverTempFiles: number;
  readonly sigtermExitCode: number;
  readonly sigtermLeftoverTempFiles: number;
  readonly panicExitCode: number;
  readonly panicDiagnosticHasLocation: boolean;
  readonly soundlessPlayExitCode: number;
  readonly soundlessPlayNamedMissingOutput: boolean;
  readonly cpalCallbackDelegatesOnlyToCore: boolean;
}

export interface KillInterruptAndOccupiedPathResult {
  readonly sigkillPointsVerified: readonly string[];
  readonly sigkillCorruptedDestinations: number;
  readonly hardLinkOutputRefusedAsUsage: boolean;
  readonly symLinkOutputRefusedAsUsage: boolean;
  readonly symLinkDestinationNotWrittenThrough: boolean;
  readonly occupiedPathMatrixCasesPassed: number;
  readonly occupiedPathMatrixTotal: number;
  readonly intoNamingRulesAndCollisionVerified: boolean;
  readonly multiInputOutputSuggestsInto: boolean;
  readonly concurrentIntoRunsWhole: boolean;
}

export interface DeterminismAndStereoResult {
  readonly renderDeterministicAcrossEnv: boolean;
  readonly infoJsonDeterministicAcrossEnv: boolean;
  readonly cliRenderMatchesPageWavBytes: boolean;
  readonly stereoLevelsVerified: readonly number[];
  readonly stereoLevelsByteExact: boolean;
  readonly multiFileStereoVerified: boolean;
  readonly invalidStereoValuesRefused: readonly string[];
  readonly invalidStereoWroteNoFiles: boolean;
}

export interface StrangerScriptAndReadmeResult {
  readonly strangerScriptGoldenOk: boolean;
  readonly strangerScriptStopsOnUnreadable: boolean;
  readonly readmeCommandsExecuted: number;
  readonly readmeCommandFailures: readonly string[];
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function newestRustSourceMtimeMs(repoRoot: string): number {
  let newest = 0;
  for (const rel of ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'deny.toml']) {
    const abs = join(repoRoot, rel);
    if (existsSync(abs)) {
      newest = Math.max(newest, statSync(abs).mtimeMs);
    }
  }
  for (const rel of readdirSync(join(repoRoot, 'crates'), { recursive: true, encoding: 'utf8' })) {
    const abs = join(repoRoot, 'crates', rel);
    const stat = statSync(abs, { throwIfNoEntry: false });
    if (stat !== undefined && stat.isFile()) {
      newest = Math.max(newest, stat.mtimeMs);
    }
  }
  return newest;
}

function ensureCliBinary(repoRoot: string, withTestHooks: boolean): string {
  const stagedName = withTestHooks ? 'lighttracker-test-hooks' : 'lighttracker';
  const stagedPath = join(repoRoot, 'target/verify-bins', stagedName);
  const newestSrc = newestRustSourceMtimeMs(repoRoot);
  if (existsSync(stagedPath) && statSync(stagedPath).mtimeMs >= newestSrc) {
    return stagedPath;
  }
  const args = [
    'build',
    '--locked',
    '--profile',
    'program',
    '-p',
    'lighttracker-cli',
    '--bin',
    'lighttracker',
    ...(withTestHooks ? ['--features', 'test-hooks'] : []),
    '--message-format=json',
  ];
  const build = spawnSync('cargo', args, {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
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
      isRecord(parsed) &&
      parsed['reason'] === 'compiler-artifact' &&
      isRecord(parsed['target']) &&
      parsed['target']['name'] === 'lighttracker' &&
      Array.isArray(parsed['target']['kind']) &&
      parsed['target']['kind'].includes('bin') &&
      typeof parsed['executable'] === 'string'
    ) {
      executable = parsed['executable'];
    }
  }
  if (executable === undefined || !existsSync(executable)) {
    throw new Error(`failed to locate built binary for ${stagedName}`);
  }
  mkdirSync(join(repoRoot, 'target/verify-bins'), { recursive: true });
  installStaged(executable, stagedPath);
  return stagedPath;
}

function withTempDir<T>(prefix: string, body: (dir: string) => T): T {
  const dir = mkdtempSync(join(tmpdir(), `lt-cli-${prefix}-`));
  try {
    return body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

async function withTempDirAsync<T>(prefix: string, body: (dir: string) => Promise<T>): Promise<T> {
  const dir = mkdtempSync(join(tmpdir(), `lt-cli-${prefix}-`));
  try {
    return await body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function runBin(
  bin: string,
  args: readonly string[],
  options: {
    readonly cwd?: string | undefined;
    readonly env?: Readonly<Record<string, string | undefined>> | undefined;
    readonly input?: Uint8Array | string | undefined;
    readonly timeoutMs?: number | undefined;
  },
): SpawnSyncReturns<string> {
  const env: NodeJS.ProcessEnv = { ...process.env, NO_COLOR: '1' };
  if (options.env !== undefined) {
    for (const [k, v] of Object.entries(options.env)) {
      if (v === undefined) {
        Reflect.deleteProperty(env, k);
      } else {
        env[k] = v;
      }
    }
  }
  return spawnSync(bin, [...args], {
    cwd: options.cwd,
    env,
    encoding: 'utf8',
    input: options.input,
    maxBuffer: 64 * 1024 * 1024,
    timeout: options.timeoutMs ?? 15_000,
    stdio: [options.input === undefined ? 'ignore' : 'pipe', 'pipe', 'pipe'],
  });
}

function runBinBytes(
  bin: string,
  args: readonly string[],
  options: {
    readonly cwd?: string;
    readonly env?: Readonly<Record<string, string | undefined>>;
    readonly input?: Uint8Array;
  },
): SpawnSyncReturns<Buffer> {
  const env: NodeJS.ProcessEnv = { ...process.env, NO_COLOR: '1', ...(options.env ?? {}) };
  return spawnSync(bin, [...args], {
    cwd: options.cwd,
    env,
    input: options.input,
    maxBuffer: 64 * 1024 * 1024,
    timeout: 15_000,
    stdio: [options.input === undefined ? 'ignore' : 'pipe', 'pipe', 'pipe'],
  });
}

function runWithStdoutPty(
  bin: string,
  args: readonly string[],
  cwd: string,
  extraEnv: Readonly<Record<string, string>>,
): { readonly status: number; readonly stdout: string; readonly stderr: string } {
  const py = [
    'import os, pty, select, subprocess, sys',
    'master, slave = pty.openpty()',
    'p = subprocess.Popen(sys.argv[1:], stdout=slave, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL)',
    'os.close(slave)',
    'chunks = []',
    'while True:',
    '    r, _, _ = select.select([master], [], [], 0.1)',
    '    if r:',
    '        try:',
    '            data = os.read(master, 65536)',
    '        except OSError:',
    '            break',
    '        if not data:',
    '            break',
    '        chunks.append(data)',
    '    elif p.poll() is not None:',
    '        break',
    'os.close(master)',
    'err = p.stderr.read()',
    'rc = p.wait()',
    'sys.stdout.buffer.write(b"".join(chunks).replace(b"\\r\\n", b"\\n"))',
    'sys.stderr.buffer.write(err)',
    'sys.exit(rc)',
  ].join('\n');
  const res = spawnSync('python3', ['-c', py, bin, ...args], {
    cwd,
    env: { ...process.env, NO_COLOR: '1', ...extraEnv },
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    timeout: 15_000,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  return { status: res.status ?? -1, stdout: res.stdout, stderr: res.stderr };
}

function pushPaddedAscii(dst: number[], text: string, len: number): void {
  const bytes = Buffer.from(text, 'utf8');
  const take = Math.min(bytes.length, len);
  for (let i = 0; i < take; i++) dst.push(bytes[i] ?? 0);
  for (let i = take; i < len; i++) dst.push(0);
}

function pushU16(dst: number[], v: number): void {
  dst.push(v & 0xff, (v >>> 8) & 0xff);
}

function pushU32(dst: number[], v: number): void {
  dst.push(v & 0xff, (v >>> 8) & 0xff, (v >>> 16) & 0xff, (v >>> 24) & 0xff);
}

function buildSynthArpXm(): Uint8Array {
  const b: number[] = [];
  for (const ch of Buffer.from('Extended Module: ', 'ascii')) b.push(ch);
  pushPaddedAscii(b, 'Sunrise Arp', 20);
  b.push(0x1a);
  pushPaddedAscii(b, 'FastTracker v2.00', 20);
  pushU16(b, 0x0104);
  pushU32(b, 276);
  pushU16(b, 6);
  pushU16(b, 0);
  pushU16(b, 4);
  pushU16(b, 4);
  pushU16(b, 2);
  pushU16(b, 1);
  pushU16(b, 6);
  pushU16(b, 125);
  const orders = [0, 1, 2, 1, 2, 3];
  for (let i = 0; i < 256; i++) b.push(orders[i] ?? 0);

  const pat0: number[] = [0x83, 49, 1, 0x83, 37, 2];
  for (let i = 0; i < 64 * 4 - 2; i++) pat0.push(0x80);
  pushU32(b, 9);
  b.push(0);
  pushU16(b, 64);
  pushU16(b, pat0.length);
  for (const v of pat0) b.push(v);

  for (const rows of [64, 64, 32]) {
    pushU32(b, 9);
    b.push(0);
    pushU16(b, rows);
    pushU16(b, 0);
  }

  for (const [name, high] of [
    ['Lead Square', 12000],
    ['Soft Bass', 8000],
  ] as const) {
    pushU32(b, 263);
    pushPaddedAscii(b, name, 22);
    b.push(0);
    pushU16(b, 1);
    pushU32(b, 40);
    for (let i = 0; i < 96 + 48 + 48 + 16 + 22; i++) b.push(0);
    pushU32(b, 64);
    pushU32(b, 0);
    pushU32(b, 64);
    b.push(64, 0, 0x11, 128, 0, 0);
    pushPaddedAscii(b, name, 22);
    let prev = 0;
    for (let i = 0; i < 32; i++) {
      const target = i < 16 ? high : -high;
      const delta = (target - prev) & 0xffff;
      prev = target;
      pushU16(b, delta);
    }
  }
  return Uint8Array.from(b);
}

function buildBrokenHeaderS3m(): Uint8Array {
  const b = new Uint8Array(96);
  b[29] = 0x17;
  b.set(Buffer.from('SCRM', 'ascii'), 44);
  return b;
}

function buildTenMinXm(): Uint8Array {
  return specialFixtureBytes('ten-min.xm');
}

function buildStereoXm(title: string, noteLeft: number, noteRight: number): Uint8Array {
  const b: number[] = [];
  for (const ch of Buffer.from('Extended Module: ', 'ascii')) b.push(ch);
  pushPaddedAscii(b, title, 20);
  b.push(0x1a);
  pushPaddedAscii(b, 'FastTracker v2.00', 20);
  pushU16(b, 0x0104);
  pushU32(b, 276);
  pushU16(b, 1);
  pushU16(b, 0);
  pushU16(b, 2);
  pushU16(b, 1);
  pushU16(b, 2);
  pushU16(b, 1);
  pushU16(b, 2);
  pushU16(b, 125);
  for (let i = 0; i < 256; i++) b.push(0);

  // Packed cell mask 0x9b = 0x80 | 0x01 (note) | 0x02 (inst) | 0x08 (effect) | 0x10 (param).
  const pat0: number[] = [0x9b, noteLeft, 1, 8, 0x00, 0x9b, noteRight, 2, 8, 0xff];
  for (let i = 0; i < 8 * 2 - 2; i++) pat0.push(0x80);
  pushU32(b, 9);
  b.push(0);
  pushU16(b, 8);
  pushU16(b, pat0.length);
  for (const v of pat0) b.push(v);

  const sampleFrames = 128;
  for (const [name, stepDivisor] of [
    ['Left Sine', 2.5],
    ['Right Sine', 5.5],
  ] as const) {
    pushU32(b, 263);
    pushPaddedAscii(b, name, 22);
    b.push(0);
    pushU16(b, 1);
    pushU32(b, 40);
    for (let i = 0; i < 96 + 48 + 48 + 16 + 22; i++) b.push(0);
    pushU32(b, sampleFrames * 2);
    pushU32(b, 0);
    pushU32(b, sampleFrames * 2);
    b.push(64, 0, 0x11, 128, 0, 0);
    pushPaddedAscii(b, name, 22);
    let prev = 0;
    for (let frame = 0; frame < sampleFrames; frame++) {
      const target = Math.max(
        -32768,
        Math.min(32767, Math.round(0.45 * Math.sin((frame + 1) / stepDivisor) * 32768)),
      );
      const delta = (target - prev) & 0xffff;
      prev = target;
      pushU16(b, delta);
    }
  }
  return Uint8Array.from(b);
}

function stripRustComments(src: string): string {
  let out = '';
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    const next = src[i + 1];
    if (ch === '"') {
      out += ch;
      i++;
      while (i < src.length) {
        if (src[i] === '\\') {
          out += src.slice(i, i + 2);
          i += 2;
          continue;
        }
        out += src[i] ?? '';
        const done = src[i] === '"';
        i++;
        if (done) break;
      }
      continue;
    }
    if (ch === '/' && next === '/') {
      while (i < src.length && src[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && next === '*') {
      i += 2;
      while (i < src.length && !(src[i] === '*' && src[i + 1] === '/')) i++;
      i += 2;
      continue;
    }
    out += ch ?? '';
    i++;
  }
  return out;
}

function stripRustStrings(src: string): string {
  let out = '';
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '"') {
      i++;
      while (i < src.length) {
        if (src[i] === '\\') {
          i += 2;
          continue;
        }
        if (src[i] === '"') {
          i++;
          break;
        }
        i++;
      }
      out += '""';
      continue;
    }
    out += ch ?? '';
    i++;
  }
  return out;
}

function stripRustCommentsAndStrings(src: string): string {
  return stripRustStrings(stripRustComments(src));
}

function stripCfgItem(src: string, attrMarker: string): string {
  let text = src;
  for (;;) {
    const idx = text.indexOf(attrMarker);
    if (idx < 0) break;
    let pos = idx + attrMarker.length;
    for (;;) {
      while (pos < text.length && /\s/.test(text[pos] ?? '')) pos++;
      if (text[pos] === '#' && text[pos + 1] === '[') {
        pos += 2;
        let attrDepth = 1;
        while (pos < text.length && attrDepth > 0) {
          if (text[pos] === '"') {
            pos++;
            while (pos < text.length) {
              if (text[pos] === '\\') {
                pos += 2;
                continue;
              }
              if (text[pos] === '"') {
                pos++;
                break;
              }
              pos++;
            }
            continue;
          }
          if (text[pos] === '[') attrDepth++;
          else if (text[pos] === ']') attrDepth--;
          pos++;
        }
        continue;
      }
      break;
    }
    let paren = 0;
    let bracket = 0;
    let brace = 0;
    let sawBrace = false;
    while (pos < text.length) {
      const ch = text[pos];
      if (ch === '"') {
        pos++;
        while (pos < text.length) {
          if (text[pos] === '\\') {
            pos += 2;
            continue;
          }
          if (text[pos] === '"') {
            pos++;
            break;
          }
          pos++;
        }
        continue;
      }
      if (ch === '(') paren++;
      else if (ch === ')' && paren > 0) paren--;
      else if (ch === '[') bracket++;
      else if (ch === ']' && bracket > 0) bracket--;
      else if (ch === '{') {
        brace++;
        sawBrace = true;
      } else if (ch === '}') {
        if (brace === 0 && paren === 0 && bracket === 0) {
          // Last field inside a struct/literal without a trailing comma: stop before enclosing `}`.
          break;
        }
        if (brace > 0) brace--;
        if (sawBrace && brace === 0 && paren === 0 && bracket === 0) {
          pos++;
          break;
        }
      } else if ((ch === ',' || ch === ';') && paren === 0 && bracket === 0 && brace === 0) {
        pos++;
        break;
      }
      pos++;
    }
    text = `${text.slice(0, idx)}${text.slice(pos)}`;
  }
  return text;
}

export function verifyCliDependencyAndWritePathCensuses(options: RepoRootOptions): DependencyAndWritePathResult {
  const { repoRoot } = options;
  const bin = ensureCliBinary(repoRoot, false);

  const tree = spawnSync(
    'cargo',
    ['tree', '--locked', '-p', 'lighttracker-cli', '-e', 'normal', '--target', 'all', '--prefix', 'none'],
    { cwd: repoRoot, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] },
  );
  if (tree.status !== 0) {
    throw new Error(`cargo tree failed (${String(tree.status)}): ${tree.stderr}`);
  }
  const forbiddenNetworkDependencyHits: string[] = [];
  for (const line of tree.stdout.split('\n')) {
    const name = (line.trim().split(' ')[0] ?? '').trim();
    if (name.length > 0 && FORBIDDEN_NETWORK_CRATES.has(name) && !forbiddenNetworkDependencyHits.includes(name)) {
      forbiddenNetworkDependencyHits.push(name);
    }
  }

  const unexpectedWriteOpenHits: string[] = [];
  const writeCallPattern = /\b(?:File::create|File::create_new|File::options|fs::write|OpenOptions::new)\b/g;
  let sawFsOsAtomicHelpers = false;
  for (const crateDir of ['crates/lighttracker-cli/src', 'crates/lighttracker-cli-core/src']) {
    const absDir = join(repoRoot, crateDir);
    for (const rel of readdirSync(absDir, { recursive: true, encoding: 'utf8' })) {
      if (!rel.endsWith('.rs')) continue;
      const relPath = `${crateDir}/${rel.replaceAll('\\', '/')}`;
      const raw = readFileSync(join(absDir, rel), 'utf8');
      const noComments = stripRustComments(raw);
      const prodWithStrings = stripCfgItem(
        stripCfgItem(noComments, '#[cfg(test)]'),
        '#[cfg(feature = "test-hooks")]',
      );
      const prod = stripRustStrings(prodWithStrings);
      if (relPath === 'crates/lighttracker-cli/src/atomic_write_os.rs') {
        sawFsOsAtomicHelpers = prod.includes('fn open_excl') && prod.includes('fn place_atomically');
      }
      for (const match of prod.matchAll(writeCallPattern)) {
        const allowed = relPath === 'crates/lighttracker-cli/src/atomic_write_os.rs' && match[0] === 'OpenOptions::new';
        if (!allowed) {
          unexpectedWriteOpenHits.push(`${relPath}: ${match[0]}`);
        }
      }
    }
  }
  if (!sawFsOsAtomicHelpers) {
    unexpectedWriteOpenHits.push('census self-check failed: atomic_write_os.rs production functions stripped');
  }

  const binBytes = readFileSync(bin);
  const containsMarker = TEST_HOOK_MARKERS.some((marker) => binBytes.includes(Buffer.from(marker, 'ascii')));
  const shippedBinaryHasNoTestHooks =
    !containsMarker &&
    withTempDir('no-hooks', (dir) => {
      const xm = buildStereoXm('Tiny', 49, 61);
      writeFileSync(join(dir, 'tiny.xm'), xm);
      const marker = join(dir, 'should-not-appear');
      const r1 = runBin(bin, ['describe'], {
        cwd: dir,
        env: { LIGHTTRACKER_TEST_FORCE_PANIC: '1' },
      });
      const r2 = runBin(bin, ['render', 'tiny.xm', '--output', 'out.wav'], {
        cwd: dir,
        env: {
          LIGHTTRACKER_TEST_FORCE_PANIC: '1',
          LIGHTTRACKER_TEST_KILL_POINT: 'after-first-write',
          LIGHTTRACKER_TEST_KILL_MARKER: marker,
        },
        timeoutMs: 5_000,
      });
      return r1.status === 0 && r2.status === 0 && !existsSync(marker);
    });

  const homeDirectoryUnchangedAfterRun = withTempDir('home-check', (dir) => {
    const fakeHome = join(dir, 'home');
    mkdirSync(fakeHome, { recursive: true });
    writeFileSync(join(dir, 's.xm'), buildStereoXm('Home', 49, 61));
    const homeEnv = {
      HOME: fakeHome,
      XDG_CONFIG_HOME: join(fakeHome, 'cfg'),
      XDG_CACHE_HOME: join(fakeHome, 'cache'),
      XDG_DATA_HOME: join(fakeHome, 'data'),
      ALSA_CONFIG_PATH: '/nonexistent',
    };
    const r1 = runBin(bin, ['describe'], { cwd: dir, env: homeEnv });
    const r2 = runBin(bin, ['info', 's.xm'], { cwd: dir, env: homeEnv });
    const r3 = runBin(bin, ['check', 's.xm'], { cwd: dir, env: homeEnv });
    const r4 = runBin(bin, ['render', 's.xm', '--output', 'out.wav'], { cwd: dir, env: homeEnv });
    const r5 = runBin(bin, ['play', 's.xm'], { cwd: dir, env: homeEnv });
    const statusesOk =
      r1.status === 0 && r2.status === 0 && r3.status === 0 && r4.status === 0 && (r5.status === 0 || r5.status === 69);
    return statusesOk && readdirSync(fakeHome).length === 0;
  });

  return {
    forbiddenNetworkDependencyHits,
    unexpectedWriteOpenHits,
    shippedBinaryHasNoTestHooks,
    homeDirectoryUnchangedAfterRun,
  };
}

interface DescribeOracleTable {
  readonly allExitCodes: ReadonlySet<number>;
  readonly exitCodeByClass: ReadonlyMap<string, number>;
  readonly allDiagnosticIds: ReadonlySet<string>;
  readonly perVerbExit: ReadonlyMap<string, ReadonlyMap<string, { readonly normal: number; readonly warn?: number }>>;
}

function loadDescribeOracle(bin: string): DescribeOracleTable {
  const res = runBin(bin, ['describe', '--format', 'json'], {});
  if (res.status !== 0) {
    throw new Error(`describe --format json failed (${String(res.status)}): ${res.stderr}`);
  }
  const parsed: unknown = JSON.parse(res.stdout);
  if (!isRecord(parsed)) throw new Error('describe JSON root is not an object');

  const allExitCodes = new Set<number>();
  const exitCodeByClass = new Map<string, number>();
  const rawExitCodes = parsed['exit_codes'];
  if (Array.isArray(rawExitCodes)) {
    for (const item of rawExitCodes) {
      if (isRecord(item) && typeof item['class'] === 'string' && typeof item['code'] === 'number') {
        allExitCodes.add(item['code']);
        exitCodeByClass.set(item['class'], item['code']);
      }
    }
  }

  const allDiagnosticIds = new Set<string>();
  const rawDiags = parsed['diagnostics'];
  if (Array.isArray(rawDiags)) {
    for (const item of rawDiags) {
      if (isRecord(item) && typeof item['code'] === 'string' && typeof item['exit_code'] === 'number') {
        allDiagnosticIds.add(item['code']);
      }
    }
  }

  const perVerbExit = new Map<string, Map<string, { readonly normal: number; readonly warn?: number }>>();
  const rawVerbs = parsed['verbs'];
  if (Array.isArray(rawVerbs)) {
    for (const verb of rawVerbs) {
      if (!isRecord(verb) || typeof verb['name'] !== 'string' || !Array.isArray(verb['diagnostics'])) continue;
      const map = new Map<string, { readonly normal: number; readonly warn?: number }>();
      for (const diag of verb['diagnostics']) {
        if (isRecord(diag) && typeof diag['id'] === 'string' && typeof diag['exit_code'] === 'number') {
          const warnCode =
            typeof diag['fail_on_warning_exit_code'] === 'number' ? diag['fail_on_warning_exit_code'] : undefined;
          map.set(
            diag['id'],
            warnCode === undefined ? { normal: diag['exit_code'] } : { normal: diag['exit_code'], warn: warnCode },
          );
        }
      }
      perVerbExit.set(verb['name'], map);
    }
  }

  return { allExitCodes, exitCodeByClass, allDiagnosticIds, perVerbExit };
}

function predictFromDescribe(
  oracle: DescribeOracleTable,
  verb: string,
  diagId: string | null,
  failOnWarning: boolean,
): number {
  if (diagId === null) {
    const okCode = oracle.exitCodeByClass.get('success');
    if (okCode === undefined) {
      throw new Error('describe --format json missing success exit_code');
    }
    return okCode;
  }
  const verbEntry = oracle.perVerbExit.get(verb)?.get(diagId);
  if (verbEntry === undefined) {
    throw new Error(`diagnostic ${diagId} missing from verbs[${verb}].diagnostics in describe --format json`);
  }
  return failOnWarning && verbEntry.warn !== undefined ? verbEntry.warn : verbEntry.normal;
}

function isValidDiagnosticObject(node: unknown): node is Record<string, unknown> {
  if (!isRecord(node)) return false;
  return (
    typeof node['id'] === 'string' &&
    typeof node['severity'] === 'string' &&
    typeof node['exit_class'] === 'string' &&
    typeof node['exit_code'] === 'number' &&
    isRecord(node['location']) &&
    typeof node['message'] === 'string' &&
    Array.isArray(node['repair']) &&
    node['repair'].every((r) => typeof r === 'string')
  );
}

function parseStrictDiagnosticsFromJson(
  raw: string,
  expectDiagnosticRoot: boolean,
): {
  readonly valid: boolean;
  readonly diags: readonly Record<string, unknown>[];
} {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { valid: false, diags: [] };
  }
  const diags: Record<string, unknown>[] = [];
  let valid = true;
  if (expectDiagnosticRoot) {
    const items = Array.isArray(parsed) ? parsed : [parsed];
    if (items.length === 0) return { valid: false, diags: [] };
    for (const item of items) {
      if (isValidDiagnosticObject(item)) {
        diags.push(item);
      } else {
        valid = false;
      }
    }
    return { valid, diags };
  }
  const visit = (node: unknown): void => {
    if (Array.isArray(node)) {
      for (const child of node) visit(child);
    } else if (isRecord(node)) {
      for (const [key, val] of Object.entries(node)) {
        if ((key === 'warnings' || key === 'findings' || key === 'refusals') && Array.isArray(val)) {
          for (const item of val) {
            if (isValidDiagnosticObject(item)) {
              diags.push(item);
            } else {
              valid = false;
            }
          }
        } else {
          visit(val);
        }
      }
    }
  };
  visit(parsed);
  return { valid, diags };
}

export function runCliHandoverItemsAndOracleCheck(options: HandoverOptions): HandoverItemsAndOracleResult {
  const { repoRoot, randomArgvCases } = options;
  const bin = ensureCliBinary(repoRoot, false);
  const oracle = loadDescribeOracle(bin);
  const unregisteredDiagnosticHits: string[] = [];
  const observedExitCodes = new Set<number>();

  const recordDiagIds = (diags: readonly Record<string, unknown>[]): void => {
    for (const d of diags) {
      const id = typeof d['id'] === 'string' ? d['id'] : '';
      if (id.length > 0 && !oracle.allDiagnosticIds.has(id) && !unregisteredDiagnosticHits.includes(id)) {
        unregisteredDiagnosticHits.push(id);
      }
    }
  };

  return withTempDir('handover', (dir) => {
    const xm = buildSynthArpXm();
    const s3mBad = buildBrokenHeaderS3m();
    const xmWarn = xm.slice();
    // Offset 76 = XM default speed (u16 LE); 0 triggers module.warning.speed_out_of_range.
    xmWarn[76] = 0;
    xmWarn[77] = 0;
    writeFileSync(join(dir, 'good.xm'), xm);
    writeFileSync(join(dir, 'warn.xm'), xmWarn);
    writeFileSync(join(dir, 'bad.s3m'), s3mBad);
    writeFileSync(join(dir, 'junk.xm'), Buffer.from('not-a-tracker-file', 'utf8'));
    writeFileSync(join(dir, 'occupied.wav'), Buffer.from('existing', 'utf8'));

    const escChar = String.fromCharCode(0x1b);
    const jsonRuns = [
      runBin(bin, ['describe', '--format', 'json'], { cwd: dir }),
      runBin(bin, ['info', 'good.xm', '--format', 'json'], { cwd: dir }),
      runBin(bin, ['check', 'good.xm', '--format', 'json'], { cwd: dir }),
      runBin(bin, ['info', 'good.xm', '--output', 'info-rep.json', '--format', 'json'], { cwd: dir }),
      runBin(bin, ['check', 'good.xm', '--output', 'check-rep.json', '--format', 'json'], { cwd: dir }),
      runBin(bin, ['render', 'good.xm', '--output', 'j.wav', '--format', 'json'], { cwd: dir }),
    ];
    const jsonOutputValidAndPipeClean = jsonRuns.every((r) => {
      if (r.status !== 0 || r.stdout.includes(escChar)) return false;
      try {
        JSON.parse(r.stdout);
        return true;
      } catch {
        return false;
      }
    });

    const ctrlName = `ctrl-${escChar}[31m-\u202e.xm`;
    writeFileSync(join(dir, ctrlName), xm);
    const ptyCtrl = runWithStdoutPty(bin, ['info', ctrlName], dir, {});
    const pipeCtrl = runBin(bin, ['info', ctrlName], { cwd: dir });
    const terminalEscapesControlChars =
      ptyCtrl.status === 0 &&
      ptyCtrl.stdout.includes('\\u{001B}') &&
      ptyCtrl.stdout.includes('\\u{202E}') &&
      !ptyCtrl.stdout.includes(`${escChar}[31m`) &&
      pipeCtrl.status === 0 &&
      pipeCtrl.stdout.includes(`${escChar}[31m`);

    const closedStdinRuns = [
      runBin(bin, ['describe'], { cwd: dir, timeoutMs: 5_000 }),
      runBin(bin, ['info', 'good.xm'], { cwd: dir, timeoutMs: 5_000 }),
      runBin(bin, ['check', 'good.xm'], { cwd: dir, timeoutMs: 5_000 }),
      runBin(bin, ['render', '-n', 'good.xm'], { cwd: dir, timeoutMs: 5_000 }),
      runBin(bin, ['info', '-'], { cwd: dir, timeoutMs: 5_000 }),
    ];
    const closedStdinNeverHangs = closedStdinRuns.every((r) => r.signal === null && r.status !== null);

    const typoVerb = runBin(bin, ['rendre', 'good.xm'], { cwd: dir });
    const typoFlag = runBin(bin, ['info', '--formta', 'json', 'good.xm'], { cwd: dir });
    const ambigPrefix = runBin(bin, ['--ver'], { cwd: dir });
    const reflexes = [
      ['render', '-f', 'good.xm'],
      ['render', '--force', 'good.xm'],
      ['render', '-y', 'good.xm'],
      ['render', '--yes', 'good.xm'],
      ['render', '-i', 'good.xm'],
      ['render', '--in-place', 'good.xm'],
      ['info', '-r', 'good.xm'],
      ['info', '-R', 'good.xm'],
      ['info', '--recursive', 'good.xm'],
      ['info', '-0', 'good.xm'],
      ['-V'],
      ['info', '--no-color', 'good.xm'],
    ] as const;
    const allReflexesRefused = reflexes.every((argv) => {
      const r = runBin(bin, argv, { cwd: dir });
      return r.status === 2 && r.stderr.includes('usage.incumbent_reflex_');
    });
    const afterDoubleDash = runBin(bin, ['info', '--', '-f'], { cwd: dir });
    const didYouMeanAndReflexesVerified =
      typoVerb.status === 2 &&
      typoVerb.stderr.includes('render') &&
      typoFlag.status === 2 &&
      typoFlag.stderr.includes('--format') &&
      ambigPrefix.status === 2 &&
      ambigPrefix.stderr.includes('--version') &&
      ambigPrefix.stderr.includes('--verbose') &&
      allReflexesRefused &&
      afterDoubleDash.status === 1 &&
      afterDoubleDash.stderr.includes('input.not_found');

    const fuzzDir = join(dir, 'fuzz');
    mkdirSync(fuzzDir, { recursive: true });
    const vocab = [
      '',
      '-',
      '--',
      '-h',
      '-V',
      '-f',
      '-y',
      '-i',
      '-r',
      '-0',
      '--help',
      '--version',
      '--format',
      'json',
      'jsonl',
      'plain',
      'xml',
      '--color',
      'never',
      '--no-color',
      '--dry-run',
      '-n',
      '-v',
      '-q',
      '--progress',
      '--output',
      '--into',
      '--overwrite',
      '--rate',
      '-1',
      '0',
      'nan',
      '--mute',
      '99',
      '--stereo-separation',
      '201',
      '--seed',
      '--jobs',
      '--fail-on',
      'warning',
      '--to',
      'flac',
      '--files-from',
      '--null',
      '--by',
      '--config',
      '--ver',
      'info',
      'check',
      'render',
      'play',
      'help',
      'explain',
      'describe',
      'rendre',
      'nonexistent.xm',
    ];
    let state = 0x517c_c1b7;
    const nextU32 = (): number => {
      state = (state ^ (state << 13)) >>> 0;
      state = (state ^ (state >>> 17)) >>> 0;
      state = (state ^ (state << 5)) >>> 0;
      return state;
    };
    let randomArgvPanics = 0;
    for (let i = 0; i < randomArgvCases; i++) {
      const len = nextU32() % 5;
      const argv: string[] = [];
      for (let j = 0; j < len; j++) {
        argv.push(vocab[nextU32() % vocab.length] ?? '');
      }
      const r = runBin(bin, argv, { cwd: fuzzDir, timeoutMs: 5_000 });
      if (r.status === 70 || r.status === null || r.stderr.includes('internal.panic') || r.stderr.includes('panicked')) {
        randomArgvPanics++;
      } else {
        observedExitCodes.add(r.status);
      }
    }

    const dryRunVerbs = [
      ['info', '-n', 'good.xm'],
      ['check', '-n', 'good.xm'],
      ['render', '-n', 'good.xm', '--output', 'dry-never.wav'],
      ['play', '-n', 'good.xm'],
      ['help', '-n', 'trash'],
      ['explain', '-n', 'output.path_occupied'],
      ['describe', '-n'],
    ] as const;
    const dryRunWorksOnEveryVerb =
      dryRunVerbs.every((argv) => {
        const isPlay = argv[0] === 'play';
        const p = runBin(bin, argv, { cwd: dir });
        const j = runBin(bin, [...argv, '--format', 'json'], { cwd: dir });
        const statusOk =
          p.status === j.status && (p.status === 0 || (isPlay && p.status === 69));
        if (!statusOk) return false;
        try {
          const obj: unknown = JSON.parse(j.stdout);
          return isRecord(obj) && obj['dry_run'] === true;
        } catch {
          return false;
        }
      }) && !existsSync(join(dir, 'dry-never.wav'));

    let allExplained = oracle.allDiagnosticIds.size === 78;
    for (const code of oracle.allDiagnosticIds) {
      const ex = runBin(bin, ['explain', code], { cwd: dir });
      if (ex.status !== 0 || !ex.stdout.includes(code)) {
        allExplained = false;
      }
    }

    const oracleMatrix: readonly {
      readonly verb: string;
      readonly args: readonly string[];
      readonly diagId: string | null;
      readonly failOnWarning?: boolean;
      readonly env?: Readonly<Record<string, string>>;
    }[] = [
      { verb: 'describe', args: ['describe'], diagId: null },
      { verb: 'info', args: ['info', 'good.xm'], diagId: null },
      { verb: 'info', args: ['info', 'missing.xm'], diagId: 'input.not_found' },
      { verb: 'info', args: ['info', 'junk.xm'], diagId: 'module.unknown_format' },
      { verb: 'info', args: ['info', 'bad.s3m'], diagId: 'module.refused' },
      { verb: 'info', args: ['info', 'good.xm', '--overwrite'], diagId: 'usage.inapplicable_option' },
      { verb: 'check', args: ['check', 'good.xm'], diagId: null },
      { verb: 'check', args: ['check', 'warn.xm'], diagId: 'module.warning.speed_out_of_range', failOnWarning: false },
      {
        verb: 'check',
        args: ['check', 'warn.xm', '--fail-on', 'warning'],
        diagId: 'module.warning.speed_out_of_range',
        failOnWarning: true,
      },
      { verb: 'check', args: ['check', 'missing.xm'], diagId: 'input.not_found' },
      { verb: 'check', args: ['check', 'junk.xm'], diagId: 'module.unknown_format' },
      { verb: 'check', args: ['check', 'bad.s3m'], diagId: 'module.refused' },
      { verb: 'check', args: ['check', 'good.xm', '--rate', '48000'], diagId: 'usage.inapplicable_option' },
      { verb: 'check', args: ['check', 'good.xm', '--to', 'wav'], diagId: null },
      { verb: 'render', args: ['render', 'good.xm', '--output', 'oracle-ok.wav'], diagId: null },
      { verb: 'render', args: ['render', 'good.xm', '--output', 'oracle-ok.flac'], diagId: null },
      { verb: 'render', args: ['render', 'good.xm', '--output', 'bad.aiff'], diagId: 'target.unsupported_output_extension' },
      {
        verb: 'render',
        args: ['render', 'good.xm', '--to', 'mp3', '--rate', '22050', '--output', 'never.mp3'],
        diagId: 'target.unsupported_rate',
      },
      { verb: 'render', args: ['render', 'good.xm', '--to', 'flac', '--output', '-'], diagId: 'usage.inapplicable_option' },
      {
        verb: 'render',
        args: ['render', 'good.xm', '--output', 'occupied.wav'],
        diagId: 'output.path_occupied',
        env: { XDG_DATA_HOME: '/dev/null' },
      },
      { verb: 'render', args: ['render', 'good.xm', '--stereo-separation', '250'], diagId: 'usage.invalid_value' },
      { verb: 'render', args: ['render', 'good.xm', '--output', '-', '--overwrite'], diagId: 'usage.inapplicable_option' },
      { verb: 'render', args: ['render', 'missing.xm', '--output', 'never.wav'], diagId: 'input.not_found' },
      { verb: 'play', args: ['play', 'good.xm'], diagId: 'env.audio_unavailable', env: { ALSA_CONFIG_PATH: '/nonexistent' } },
      { verb: 'explain', args: ['explain', 'not.a.real.id'], diagId: 'usage.unknown_diagnostic' },
      { verb: 'help', args: ['help', 'trash'], diagId: null },
      { verb: 'info', args: ['--by', 'alice', 'info', 'good.xm'], diagId: 'usage.unknown_option' },
    ];
    let describeOraclePredictionsMatched = 0;
    for (const c of oracleMatrix) {
      const r = runBin(bin, [...c.args, '--format', 'json'], { cwd: dir, env: c.env });
      if (r.status !== null) observedExitCodes.add(r.status);
      // On soundless Linux, libasound writes C-level stderr lines before lighttracker emits its JSON diagnostic.
      const cleanErr =
        c.verb === 'play'
          ? r.stderr
              .split('\n')
              .filter((line) => !line.startsWith('ALSA lib '))
              .join('\n')
              .trim()
          : r.stderr.trim();
      const cleanOut = r.stdout.trim();
      if (c.diagId === null) {
        const outParsed = parseStrictDiagnosticsFromJson(cleanOut, false);
        const errParsed =
          cleanErr.length === 0
            ? { valid: true, diags: [] as readonly Record<string, unknown>[] }
            : parseStrictDiagnosticsFromJson(cleanErr, true);
        recordDiagIds(outParsed.diags);
        recordDiagIds(errParsed.diags);
        const predicted = predictFromDescribe(oracle, c.verb, null, false);
        if (outParsed.valid && errParsed.valid && r.status === predicted) {
          describeOraclePredictionsMatched++;
        }
      } else {
        const fromCheckStdout = c.verb === 'check' && !c.diagId.startsWith('usage.');
        const primaryStream = fromCheckStdout ? cleanOut : cleanErr;
        const parsed = parseStrictDiagnosticsFromJson(primaryStream, !fromCheckStdout);
        recordDiagIds(parsed.diags);
        const matchedDiag = parsed.diags.find((d) => d['id'] === c.diagId);
        if (parsed.valid && matchedDiag !== undefined && typeof matchedDiag['id'] === 'string') {
          const predicted = predictFromDescribe(oracle, c.verb, matchedDiag['id'], c.failOnWarning === true);
          if (r.status === predicted) {
            describeOraclePredictionsMatched++;
          }
        }
      }
    }

    const unmappedCodesNeverReturned =
      ![5, 75, 78].some((c) => oracle.allExitCodes.has(c) || observedExitCodes.has(c));

    const byRes = runBin(bin, ['info', '--by', 'alice', 'good.xm'], { cwd: dir });
    const cfgRes = runBin(bin, ['info', '--config', 'lt.toml', 'good.xm'], { cwd: dir });
    const noConfigAndNoByVerified =
      byRes.status === 2 &&
      byRes.stderr.includes('usage.unknown_option') &&
      cfgRes.status === 2 &&
      cfgRes.stderr.includes('usage.unknown_option');

    const piped = runBinBytes(bin, ['render', '-'], { cwd: dir, input: xm });
    const fileRef = readFileSync(join(dir, 'oracle-ok.wav'));
    const stdinToStdoutFilterWorks = piped.status === 0 && Buffer.compare(piped.stdout, fileRef) === 0;

    const infoJl = runBin(bin, ['info', 'good.xm', '--format', 'jsonl'], { cwd: dir });
    const renderJl = runBin(bin, ['render', 'good.xm', '--into', 'jl-out', '--format', 'jsonl', '--progress'], {
      cwd: dir,
    });
    const checkFramedJsonl = (raw: string, expectedSchema: string, expectedBodyCount: number): boolean => {
      const lines = raw
        .trim()
        .split('\n')
        .filter((l) => l.length > 0);
      if (lines.length !== expectedBodyCount + 2) return false;
      const hdr: unknown = JSON.parse(lines[0] ?? '{}');
      const trl: unknown = JSON.parse(lines[lines.length - 1] ?? '{}');
      if (!isRecord(hdr) || !isRecord(trl)) return false;
      const hdrOnlyDollar = Object.keys(hdr).every((k) => k.startsWith('$'));
      const trlOnlyDollar = Object.keys(trl).every((k) => k.startsWith('$'));
      if (!hdrOnlyDollar || !trlOnlyDollar) return false;
      if (hdr['$schema'] !== expectedSchema || trl['$end'] !== expectedBodyCount || trl['$exit'] !== 0) return false;
      for (const bodyLine of lines.slice(1, -1)) {
        const body: unknown = JSON.parse(bodyLine);
        if (!isRecord(body) || typeof body['input'] !== 'string') return false;
        if ('format' in body) return false;
      }
      return true;
    };
    const jsonlFramingVerified =
      infoJl.status === 0 &&
      renderJl.status === 0 &&
      checkFramedJsonl(infoJl.stdout, 'lighttracker.info@1', 1) &&
      checkFramedJsonl(renderJl.stdout, 'lighttracker.render@1', 1) &&
      renderJl.stderr.includes('"$schema":"lighttracker.progress@1"') &&
      renderJl.stderr.includes('"$end":');

    return {
      jsonOutputValidAndPipeClean,
      terminalEscapesControlChars,
      closedStdinNeverHangs,
      didYouMeanAndReflexesVerified,
      randomArgvChecked: randomArgvCases,
      randomArgvPanics,
      dryRunWorksOnEveryVerb,
      allRegisteredDiagnosticsExercised: allExplained,
      unregisteredDiagnosticHits,
      describeOraclePredictionsMatched,
      describeOracleCases: oracleMatrix.length,
      unmappedCodesNeverReturned,
      noConfigAndNoByVerified,
      stdinToStdoutFilterWorks,
      jsonlFramingVerified,
    };
  });
}

export function runCliSignalsPipesPanicAndPlayChecks(options: RepoRootOptions): SignalsPipesPanicAndPlayResult {
  const { repoRoot } = options;
  const bin = ensureCliBinary(repoRoot, false);
  const hookBin = ensureCliBinary(repoRoot, true);

  return withTempDir('signals', (dir) => {
    const xm = buildSynthArpXm();
    const tenMin = buildTenMinXm();
    writeFileSync(join(dir, 'big.xm'), xm);
    writeFileSync(join(dir, 'ten-min.xm'), tenMin);

    const pipePy = [
      'import json, subprocess, sys',
      'p = subprocess.Popen([sys.argv[1], "render", "big.xm"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL)',
      'p.stdout.close()',
      'err = p.stderr.read()',
      'rc = p.wait()',
      'print(json.dumps({"code": (128 - rc) if rc < 0 else rc, "stderr_len": len(err)}))',
    ].join('\n');
    const pipeRes = spawnSync('python3', ['-c', pipePy, bin], { cwd: dir, encoding: 'utf8', timeout: 15_000 });
    const pipeParsed: unknown = JSON.parse(pipeRes.stdout.trim());
    const closedPipeExitCode = isRecord(pipeParsed) && typeof pipeParsed['code'] === 'number' ? pipeParsed['code'] : -1;
    const closedPipeStderrBytes =
      isRecord(pipeParsed) && typeof pipeParsed['stderr_len'] === 'number' ? pipeParsed['stderr_len'] : -1;

    const sigPy = [
      'import json, os, signal, subprocess, sys, time',
      'bin_path, out_dir, sig_num = sys.argv[1], sys.argv[2], int(sys.argv[3])',
      'os.makedirs(out_dir, exist_ok=True)',
      'dest = os.path.join(out_dir, "ten.wav")',
      'p = subprocess.Popen([bin_path, "render", "ten-min.xm", "--output", dest], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)',
      'saw_tmp = False',
      'deadline = time.monotonic() + 15.0',
      'while time.monotonic() < deadline:',
      '    if any(n.startswith(".lighttracker-tmp-") for n in os.listdir(out_dir)):',
      '        saw_tmp = True',
      '        break',
      '    if p.poll() is not None:',
      '        break',
      '    time.sleep(0.005)',
      'if saw_tmp:',
      '    p.send_signal(sig_num)',
      'rc = p.wait(timeout=15)',
      'leftovers = [n for n in os.listdir(out_dir) if n.startswith(".lighttracker-tmp-")]',
      'print(json.dumps({"saw_tmp": saw_tmp, "code": (128 - rc) if rc < 0 else rc, "leftovers": len(leftovers), "dest_exists": os.path.exists(dest)}))',
    ].join('\n');

    const runSig = (sigNum: number, sub: string): { readonly code: number; readonly leftovers: number } => {
      const r = spawnSync('python3', ['-c', sigPy, bin, join(dir, sub), String(sigNum)], {
        cwd: dir,
        encoding: 'utf8',
        timeout: 20_000,
      });
      const data: unknown = JSON.parse(r.stdout.trim());
      if (
        !isRecord(data) ||
        data['saw_tmp'] !== true ||
        data['dest_exists'] !== false ||
        typeof data['code'] !== 'number' ||
        typeof data['leftovers'] !== 'number'
      ) {
        return { code: -1, leftovers: 99 };
      }
      return { code: data['code'], leftovers: data['leftovers'] };
    };
    const intRes = runSig(2, 'sigint-out');
    const termRes = runSig(15, 'sigterm-out');

    const panicRes = runBin(hookBin, ['describe'], {
      cwd: dir,
      env: { LIGHTTRACKER_TEST_FORCE_PANIC: '1' },
    });
    const panicExitCode = panicRes.status ?? -1;
    const panicDiagnosticHasLocation =
      panicRes.stderr.includes('internal.panic') && /app\.rs:\d+/.test(panicRes.stderr);

    const playRes = runBin(bin, ['play', 'big.xm'], {
      cwd: dir,
      env: { ALSA_CONFIG_PATH: '/nonexistent' },
      timeoutMs: 10_000,
    });
    const soundlessPlayExitCode = playRes.status ?? -1;
    const soundlessPlayNamedMissingOutput =
      playRes.stderr.includes('env.audio_unavailable') && /audio output/i.test(playRes.stderr);

    const cpalSrc = readFileSync(join(repoRoot, 'crates/lighttracker-transport/src/cpal_adapter.rs'), 'utf8');
    const cleanCpal = stripRustCommentsAndStrings(cpalSrc);
    const closurePattern = /move\s*\|data:\s*&mut\s*\[(?:f32|i16|u16|i32)\][^|]*\|\s*\{([^}]*)\}/g;
    const closureBodies = [...cleanCpal.matchAll(closurePattern)].map((m) => (m[1] ?? '').trim());
    const expectedCalls = [
      'core.render_into_f32(data);',
      'core.render_into_i16(data);',
      'core.render_into_u16(data);',
      'core.render_into_i32(data);',
    ];
    const buildStreamCalls = (cleanCpal.match(/\bbuild_output_stream\b/g) ?? []).length;
    const cpalCallbackDelegatesOnlyToCore =
      buildStreamCalls === 4 &&
      closureBodies.length === 4 &&
      expectedCalls.every((call) => closureBodies.includes(call)) &&
      closureBodies.every((body) => /^core\.render_into_(?:f32|i16|u16|i32)\(data\);$/.test(body));

    return {
      closedPipeExitCode,
      closedPipeStderrBytes,
      sigintExitCode: intRes.code,
      sigintLeftoverTempFiles: intRes.leftovers,
      sigtermExitCode: termRes.code,
      sigtermLeftoverTempFiles: termRes.leftovers,
      panicExitCode,
      panicDiagnosticHasLocation,
      soundlessPlayExitCode,
      soundlessPlayNamedMissingOutput,
      cpalCallbackDelegatesOnlyToCore,
    };
  });
}

export function runCliKillInterruptAndOccupiedPathChecks(options: RepoRootOptions): KillInterruptAndOccupiedPathResult {
  const { repoRoot } = options;
  const bin = ensureCliBinary(repoRoot, false);
  const hookBin = ensureCliBinary(repoRoot, true);

  return withTempDir('writes', (dir) => {
    const xm = buildSynthArpXm();
    writeFileSync(join(dir, 'a.xm'), xm);
    writeFileSync(join(dir, 'b.xm'), xm);

    const killPoints = ['after-first-write', 'mid-write', 'before-rename'] as const;
    const sigkillPointsVerified: string[] = [];
    let sigkillCorruptedDestinations = 0;
    const sentinel = Buffer.from('PREEXISTING-SENTINEL-WHOLE-FILE-BYTES', 'utf8');
    const killPy = [
      'import os, signal, subprocess, sys, time',
      'bin_path, dest, point, marker = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]',
      'env = dict(os.environ)',
      'env["XDG_DATA_HOME"] = "/dev/null"',
      'env["LIGHTTRACKER_TEST_KILL_POINT"] = point',
      'env["LIGHTTRACKER_TEST_KILL_MARKER"] = marker',
      'p = subprocess.Popen([bin_path, "render", "a.xm", "--output", dest, "--overwrite"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)',
      'deadline = time.monotonic() + 15.0',
      'while not os.path.exists(marker) and time.monotonic() < deadline:',
      '    time.sleep(0.01)',
      'if not os.path.exists(marker):',
      '    p.kill()',
      '    p.wait()',
      '    sys.exit(2)',
      'p.send_signal(signal.SIGKILL)',
      'p.wait()',
      'sys.exit(0)',
    ].join('\n');

    for (const point of killPoints) {
      const dest = join(dir, `kill-${point}.wav`);
      const marker = join(dir, `marker-${point}`);
      writeFileSync(dest, sentinel);
      const r = spawnSync('python3', ['-c', killPy, hookBin, dest, point, marker], {
        cwd: dir,
        encoding: 'utf8',
        timeout: 20_000,
      });
      if (r.status === 0) {
        sigkillPointsVerified.push(point);
      }
      if (Buffer.compare(readFileSync(dest), sentinel) !== 0) {
        sigkillCorruptedDestinations++;
      }
    }

    const hardLink = join(dir, 'hard.wav');
    linkSync(join(dir, 'a.xm'), hardLink);
    const hardRes = runBin(bin, ['render', 'a.xm', '--output', 'hard.wav', '--overwrite'], {
      cwd: dir,
      env: { XDG_DATA_HOME: '/dev/null' },
    });
    const hardLinkOutputRefusedAsUsage = hardRes.status === 2 && Buffer.compare(readFileSync(join(dir, 'a.xm')), xm) === 0;

    const symLink = join(dir, 'sym.wav');
    symlinkSync(join(dir, 'a.xm'), symLink);
    const symRes = runBin(bin, ['render', 'a.xm', '--output', 'sym.wav', '--overwrite'], {
      cwd: dir,
      env: { XDG_DATA_HOME: '/dev/null' },
    });
    const symLinkOutputRefusedAsUsage = symRes.status === 2 && Buffer.compare(readFileSync(join(dir, 'a.xm')), xm) === 0;

    const victim = join(dir, 'victim.wav');
    const victimBytes = Buffer.from('VICTIM-MUST-NOT-BE-TOUCHED', 'utf8');
    writeFileSync(victim, victimBytes);
    const linkOut = join(dir, 'link-out.wav');
    symlinkSync(victim, linkOut);
    const linkRes = runBin(bin, ['render', 'a.xm', '--output', 'link-out.wav', '--overwrite'], {
      cwd: dir,
      env: { XDG_DATA_HOME: '/dev/null' },
    });
    const symLinkDestinationNotWrittenThrough =
      linkRes.status === 0 &&
      Buffer.compare(readFileSync(victim), victimBytes) === 0 &&
      !lstatSync(linkOut).isSymbolicLink() &&
      readFileSync(linkOut).subarray(0, 4).toString('ascii') === 'RIFF';

    const xdg = join(dir, 'xdg-trash');
    mkdirSync(xdg, { recursive: true });
    let occupiedPathMatrixCasesPassed = 0;
    const matrixDir = join(dir, 'matrix');
    mkdirSync(matrixDir, { recursive: true });
    writeFileSync(join(matrixDir, 'a.xm'), xm);
    mkdirSync(join(matrixDir, 'existing-dir.wav'), { recursive: true });
    const oldMarker = Buffer.from('OLD-OCCUPIED-CONTENT', 'utf8');
    const isWav = (p: string): boolean => readFileSync(p).subarray(0, 4).toString('ascii') === 'RIFF';
    const isOld = (p: string): boolean => Buffer.compare(readFileSync(p), oldMarker) === 0;

    const matrixCases: readonly (() => boolean)[] = [
      () => {
        const p = join(matrixDir, 'c1.wav');
        writeFileSync(p, oldMarker);
        const r = runBin(bin, ['render', 'a.xm', '--output', 'c1.wav'], { cwd: matrixDir, env: { XDG_DATA_HOME: xdg } });
        return r.status === 0 && isWav(p) && existsSync(join(xdg, 'Trash/files/c1.wav'));
      },
      () => {
        const p = join(matrixDir, 'c2.wav');
        writeFileSync(p, oldMarker);
        const r = runBin(bin, ['render', 'a.xm', '--output', 'c2.wav'], {
          cwd: matrixDir,
          env: { XDG_DATA_HOME: '/dev/null' },
        });
        return r.status === 1 && isOld(p);
      },
      () => {
        const p = join(matrixDir, 'c3.wav');
        writeFileSync(p, oldMarker);
        const r = runBin(bin, ['render', 'a.xm', '--output', 'c3.wav', '--overwrite'], {
          cwd: matrixDir,
          env: { XDG_DATA_HOME: '/dev/null' },
        });
        return r.status === 0 && isWav(p);
      },
      () => {
        const p = join(matrixDir, 'a.wav');
        writeFileSync(p, oldMarker);
        const r = runWithStdoutPty(bin, ['render', 'a.xm'], matrixDir, { XDG_DATA_HOME: xdg });
        return r.status === 1 && isOld(p);
      },
      () => {
        const xdg5 = join(dir, 'xdg-case5');
        mkdirSync(xdg5, { recursive: true });
        const p = join(matrixDir, 'a.wav');
        writeFileSync(p, oldMarker);
        const r = runWithStdoutPty(bin, ['render', 'a.xm', '--overwrite'], matrixDir, { XDG_DATA_HOME: xdg5 });
        return (
          r.status === 0 &&
          isWav(p) &&
          existsSync(join(xdg5, 'Trash/files/a.wav')) &&
          r.stderr.includes('output.trashed_existing')
        );
      },
      () => {
        const p = join(matrixDir, 'a.wav');
        writeFileSync(p, oldMarker);
        const r = runWithStdoutPty(bin, ['render', 'a.xm'], matrixDir, { XDG_DATA_HOME: '/dev/null' });
        return r.status === 1 && isOld(p);
      },
      () => {
        const p = join(matrixDir, 'a.wav');
        writeFileSync(p, oldMarker);
        const r = runWithStdoutPty(bin, ['render', 'a.xm', '--overwrite'], matrixDir, { XDG_DATA_HOME: '/dev/null' });
        return r.status === 0 && isWav(p);
      },
      () => {
        const d = join(matrixDir, 'into8');
        mkdirSync(d, { recursive: true });
        const p = join(d, 'a.wav');
        writeFileSync(p, oldMarker);
        const r = runBin(bin, ['render', 'a.xm', '--into', d], { cwd: matrixDir, env: { XDG_DATA_HOME: xdg } });
        return r.status === 1 && isOld(p);
      },
      () => {
        const xdg9 = join(dir, 'xdg-case9');
        mkdirSync(xdg9, { recursive: true });
        const d = join(matrixDir, 'into9');
        mkdirSync(d, { recursive: true });
        const p = join(d, 'a.wav');
        writeFileSync(p, oldMarker);
        const r = runBin(bin, ['render', 'a.xm', '--into', d, '--overwrite'], {
          cwd: matrixDir,
          env: { XDG_DATA_HOME: xdg9 },
        });
        return (
          r.status === 0 &&
          isWav(p) &&
          existsSync(join(xdg9, 'Trash/files/a.wav')) &&
          r.stderr.includes('output.trashed_existing')
        );
      },
      () => {
        const r = runBin(bin, ['render', 'a.xm', '--output', 'existing-dir.wav', '--overwrite'], {
          cwd: matrixDir,
          env: { XDG_DATA_HOME: '/dev/null' },
        });
        return r.status === 1 && r.stderr.includes('output.path_is_directory');
      },
    ];
    for (const runCase of matrixCases) {
      if (runCase()) occupiedPathMatrixCasesPassed++;
    }

    const sub1 = join(dir, 'sub1');
    const sub2 = join(dir, 'sub2');
    const sub3 = join(dir, 'sub3');
    mkdirSync(sub1, { recursive: true });
    mkdirSync(sub2, { recursive: true });
    mkdirSync(sub3, { recursive: true });
    const nfdFile = join(sub1, 'cafe\u0301.xm');
    const nfcFile = join(sub2, 'caf\u00e9.xm');
    const reservedFile = join(sub3, 'CON.xm');
    writeFileSync(nfdFile, xm);
    writeFileSync(nfcFile, xm);
    writeFileSync(reservedFile, xm);
    const intoOut = join(dir, 'into-naming');
    const intoRes = runBin(bin, ['render', nfdFile, nfcFile, reservedFile, '--into', intoOut], { cwd: dir });
    const intoFiles = existsSync(intoOut) ? readdirSync(intoOut).sort() : [];
    const intoNamingRulesAndCollisionVerified =
      intoRes.status === 0 &&
      intoFiles.length === 3 &&
      intoFiles.every((f) => f === f.normalize('NFC') && f.endsWith('.wav') && isWav(join(intoOut, f))) &&
      !intoFiles.some((f) => f.toLowerCase() === 'con.wav');

    const multiOut = runBin(bin, ['render', 'a.xm', 'b.xm', '--output', 'both.wav'], { cwd: dir });
    const multiInputOutputSuggestsInto =
      multiOut.status === 2 && multiOut.stderr.includes('--into') && !existsSync(join(dir, 'both.wav'));

    const concOut = join(dir, 'concurrent-into');
    const concPy = [
      'import subprocess, sys',
      'bin_path, out_dir = sys.argv[1], sys.argv[2]',
      'p1 = subprocess.Popen([bin_path, "render", "a.xm", "--into", out_dir])',
      'p2 = subprocess.Popen([bin_path, "render", "b.xm", "--into", out_dir])',
      'sys.exit(0 if (p1.wait() == 0 and p2.wait() == 0) else 1)',
    ].join('\n');
    const concRes = spawnSync('python3', ['-c', concPy, bin, concOut], {
      cwd: dir,
      encoding: 'utf8',
      timeout: 20_000,
    });
    const concEntries = existsSync(concOut) ? readdirSync(concOut) : [];
    const concurrentIntoRunsWhole =
      concRes.status === 0 &&
      concEntries.includes('a.wav') &&
      concEntries.includes('b.wav') &&
      !concEntries.some((n) => n.startsWith('.lighttracker-tmp-')) &&
      isWav(join(concOut, 'a.wav')) &&
      isWav(join(concOut, 'b.wav'));

    return {
      sigkillPointsVerified,
      sigkillCorruptedDestinations,
      hardLinkOutputRefusedAsUsage,
      symLinkOutputRefusedAsUsage,
      symLinkDestinationNotWrittenThrough,
      occupiedPathMatrixCasesPassed,
      occupiedPathMatrixTotal: matrixCases.length,
      intoNamingRulesAndCollisionVerified,
      multiInputOutputSuggestsInto,
      concurrentIntoRunsWhole,
    };
  });
}

async function renderViaShippedHost(bytes: Uint8Array, stereoSeparation: number): Promise<{
  readonly wav: Uint8Array;
  readonly preDitherMonoEqual: boolean;
}> {
  const opened = getShippedHost().openSong(bytes);
  if (!opened.ok) {
    throw new Error(`engine host refused synthetic/corpus module: ${JSON.stringify(opened.error)}`);
  }
  const song = opened.value;
  try {
    if (stereoSeparation === 100) {
      const encoder = encoderOf('wav', 48000);
      try {
        const rendered = renderSong(song, 48000, EXPORT_BLOCK_FRAMES, encoder, () => {}, DEFAULT_LISTENING);
        return { wav: new Uint8Array(await rendered.file.arrayBuffer()), preDitherMonoEqual: false };
      } finally {
        encoder.free();
      }
    }
    const frames = song.measure(48000, 'none').frames;
    const engine = song.engine({ sampleRate: 48000, mode: 'pass', snapshotFrames: 'none' });
    const encoder = encoderOf('wav', 48000);
    let preDitherMonoEqual = true;
    try {
      engine.setStereoSeparation(stereoSeparation);
      const left = new Float32Array(EXPORT_BLOCK_FRAMES);
      const right = new Float32Array(EXPORT_BLOCK_FRAMES);
      const chunks: Uint8Array[] = [];
      for (let rendered = 0; rendered < frames; ) {
        const count = Math.min(EXPORT_BLOCK_FRAMES, frames - rendered);
        engine.render(left, right, count, 0);
        if (stereoSeparation === 0) {
          for (let i = 0; i < count; i++) {
            if (left[i] !== right[i]) {
              preDitherMonoEqual = false;
              break;
            }
          }
        }
        const part =
          count === EXPORT_BLOCK_FRAMES
            ? encoder.write(left, right)
            : encoder.write(left.subarray(0, count), right.subarray(0, count));
        if (part.length > 0) chunks.push(part);
        rendered += count;
      }
      const { head, tail } = encoder.finish();
      if (tail.length > 0) chunks.push(tail);
      const total = head.length + chunks.reduce((sum, c) => sum + c.length, 0);
      const out = new Uint8Array(total);
      out.set(head, 0);
      let off = head.length;
      for (const c of chunks) {
        out.set(c, off);
        off += c.length;
      }
      return { wav: out, preDitherMonoEqual };
    } finally {
      encoder.free();
      engine.free();
    }
  } finally {
    song.free();
  }
}

export async function runCliDeterminismAndStereoChecks(
  options: RepoRootOptions,
): Promise<DeterminismAndStereoResult> {
  const { repoRoot } = options;
  const bin = ensureCliBinary(repoRoot, false);

  return withTempDirAsync('det-stereo', async (dir) => {
    const xmA = buildStereoXm('Alpha', 49, 61);
    const xmB = buildStereoXm('Beta', 45, 57);

    const envDir1 = join(dir, 'env1');
    const envDir2 = join(dir, 'env2');
    const songs1 = join(envDir1, 'songs');
    const songs2 = join(envDir2, 'songs');
    mkdirSync(songs1, { recursive: true });
    mkdirSync(songs2, { recursive: true });
    writeFileSync(join(songs1, 'a.xm'), xmA);
    writeFileSync(join(songs1, 'b.xm'), xmB);
    writeFileSync(join(songs2, 'b.xm'), xmB);
    writeFileSync(join(songs2, 'a.xm'), xmA);

    const out1 = join(envDir1, 'out');
    const out2 = join(envDir2, 'out');
    const r1 = runBin(bin, ['render', 'songs', '--into', out1, '--jobs', '1'], {
      cwd: envDir1,
      env: { LC_ALL: 'C', TZ: 'UTC' },
    });
    const r2 = runBin(bin, ['render', 'songs', '--into', out2, '--jobs', '2'], {
      cwd: envDir2,
      env: { LC_ALL: 'C.UTF-8', TZ: 'Pacific/Kiritimati' },
    });
    const altSeed = join(envDir1, 'alt-seed.wav');
    const rSeed = runBin(bin, ['render', 'songs/a.xm', '--output', altSeed, '--seed', '12345'], { cwd: envDir1 });

    const listFile = join(envDir1, 'list.nul');
    writeFileSync(listFile, Buffer.from('songs/a.xm\0songs/b.xm\0', 'utf8'));
    const outFf = join(envDir1, 'out-ff');
    const rFf = runBin(bin, ['render', '--files-from', listFile, '--null', '--into', outFf], { cwd: envDir1 });

    const renderDeterministicAcrossEnv =
      r1.status === 0 &&
      r2.status === 0 &&
      rSeed.status === 0 &&
      rFf.status === 0 &&
      Buffer.compare(readFileSync(join(out1, 'a.wav')), readFileSync(join(out2, 'a.wav'))) === 0 &&
      Buffer.compare(readFileSync(join(out1, 'b.wav')), readFileSync(join(out2, 'b.wav'))) === 0 &&
      Buffer.compare(readFileSync(join(out1, 'a.wav')), readFileSync(join(outFf, 'a.wav'))) === 0 &&
      Buffer.compare(readFileSync(join(out1, 'a.wav')), readFileSync(altSeed)) !== 0;

    const info1 = runBin(bin, ['info', 'songs', '--format', 'json'], {
      cwd: envDir1,
      env: { LC_ALL: 'C', TZ: 'UTC' },
    });
    const info2 = runBin(bin, ['info', 'songs', '--format', 'json'], {
      cwd: envDir2,
      env: { LC_ALL: 'C.UTF-8', TZ: 'Pacific/Kiritimati' },
    });
    const infoJsonDeterministicAcrossEnv =
      info1.status === 0 && info2.status === 0 && info1.stdout === info2.stdout;

    const pickedFormats = new Set<string>();
    let cliRenderMatchesPageWavBytes = true;
    const parityDir = join(dir, 'parity');
    mkdirSync(parityDir, { recursive: true });
    for (const entry of CORPUS) {
      if (pickedFormats.has(entry.format)) continue;
      pickedFormats.add(entry.format);
      const rawBytes = entry.bytes();
      const inPath = join(parityDir, entry.fileName);
      const outPath = join(parityDir, `${entry.fileName}.wav`);
      writeFileSync(inPath, rawBytes);
      const cliRun = runBin(bin, ['render', inPath, '--output', outPath], { cwd: parityDir });
      if (cliRun.status !== 0) {
        cliRenderMatchesPageWavBytes = false;
        break;
      }
      const page = await renderViaShippedHost(rawBytes, 100);
      if (Buffer.compare(readFileSync(outPath), page.wav) !== 0) {
        cliRenderMatchesPageWavBytes = false;
        break;
      }
    }
    if (pickedFormats.size < 8) {
      cliRenderMatchesPageWavBytes = false;
    }

    const stereoLevels = [0, 50, 62.5, 200] as const;
    const stereoLevelsVerified: number[] = [];
    let stereoLevelsByteExact = true;
    const wavByLevel = new Map<number, Buffer>();
    const stereoPath = join(dir, 'stereo-a.xm');
    const stereoPathB = join(dir, 'stereo-b.xm');
    writeFileSync(stereoPath, xmA);
    writeFileSync(stereoPathB, xmB);

    for (const level of stereoLevels) {
      const outWav = join(dir, `sep-${String(level)}.wav`);
      const r = runBin(
        bin,
        ['render', stereoPath, '--stereo-separation', String(level), '--output', outWav],
        { cwd: dir },
      );
      if (r.status !== 0) {
        stereoLevelsByteExact = false;
        continue;
      }
      const cliWav = readFileSync(outWav);
      const page = await renderViaShippedHost(xmA, level);
      const exact = Buffer.compare(cliWav, page.wav) === 0 && (level !== 0 || page.preDitherMonoEqual);
      if (exact) {
        stereoLevelsVerified.push(level);
        wavByLevel.set(level, cliWav);
      } else {
        stereoLevelsByteExact = false;
      }
    }
    const w0 = wavByLevel.get(0);
    const w50 = wavByLevel.get(50);
    const w200 = wavByLevel.get(200);
    if (
      w0 === undefined ||
      w50 === undefined ||
      w200 === undefined ||
      Buffer.compare(w0, w50) === 0 ||
      Buffer.compare(w50, w200) === 0
    ) {
      stereoLevelsByteExact = false;
    }

    const multiDir = join(dir, 'stereo-multi');
    const multiRes = runBin(
      bin,
      ['render', stereoPath, stereoPathB, '--stereo-separation', '50', '--into', multiDir],
      { cwd: dir },
    );
    const pageB50 = await renderViaShippedHost(xmB, 50);
    const multiFileStereoVerified =
      multiRes.status === 0 &&
      w50 !== undefined &&
      Buffer.compare(readFileSync(join(multiDir, 'stereo-a.wav')), w50) === 0 &&
      Buffer.compare(readFileSync(join(multiDir, 'stereo-b.wav')), pageB50.wav) === 0;

    const invalidDir = join(dir, 'invalid-stereo-out');
    mkdirSync(invalidDir, { recursive: true });
    const invalidInputs = ['201', '-1', 'wide', 'nan', 'inf'] as const;
    const invalidStereoValuesRefused: string[] = [];
    for (const raw of invalidInputs) {
      const target = join(invalidDir, `invalid-${raw}.wav`);
      const r = runBin(
        bin,
        ['render', stereoPath, '--stereo-separation', raw, '--output', target],
        { cwd: dir },
      );
      if (r.status === 2 && r.stderr.includes('0..=200')) {
        invalidStereoValuesRefused.push(raw);
      }
    }
    const invalidStereoWroteNoFiles = readdirSync(invalidDir).length === 0;

    return {
      renderDeterministicAcrossEnv,
      infoJsonDeterministicAcrossEnv,
      cliRenderMatchesPageWavBytes,
      stereoLevelsVerified,
      stereoLevelsByteExact,
      multiFileStereoVerified,
      invalidStereoValuesRefused,
      invalidStereoWroteNoFiles,
    };
  });
}

export function runCliStrangerScriptAndReadmeCheck(options: RepoRootOptions): StrangerScriptAndReadmeResult {
  const { repoRoot } = options;
  const bin = ensureCliBinary(repoRoot, false);
  const scriptPath = join(repoRoot, 'crates/lighttracker-cli/tests/golden/stranger-script.sh');
  const scriptText = readFileSync(scriptPath, 'utf8');
  const scriptLines = scriptText
    .split('\n')
    .map((l) => l.trim())
    .filter((l) => l.length > 0 && !l.startsWith('#'));

  return withTempDir('stranger-readme', (dir) => {
    const binDir = join(dir, 'bin');
    mkdirSync(binDir, { recursive: true });
    symlinkSync(bin, join(binDir, 'lighttracker'));
    const pathEnv = `${binDir}:${process.env['PATH'] ?? ''}`;

    const cleanIn = join(dir, 'clean-in');
    const cleanOut = join(dir, 'clean-out');
    mkdirSync(cleanIn, { recursive: true });
    const xm = buildSynthArpXm();
    writeFileSync(join(cleanIn, 'one.xm'), xm);
    writeFileSync(join(cleanIn, 'two.xm'), xm);
    const cleanRun = spawnSync('sh', [scriptPath, cleanIn, cleanOut], {
      cwd: dir,
      env: { ...process.env, PATH: pathEnv, NO_COLOR: '1' },
      encoding: 'utf8',
      timeout: 15_000,
    });
    const noLoopsOrParsing =
      scriptLines.length === 3 &&
      !/\b(?:for|while|grep|awk|jq|sed|cut)\b/.test(scriptText);
    const strangerScriptGoldenOk =
      noLoopsOrParsing &&
      cleanRun.status === 0 &&
      existsSync(join(cleanOut, 'one.wav')) &&
      existsSync(join(cleanOut, 'two.wav'));

    const badIn = join(dir, 'bad-in');
    const badOut = join(dir, 'bad-out');
    mkdirSync(badIn, { recursive: true });
    writeFileSync(join(badIn, 'one.xm'), xm);
    writeFileSync(join(badIn, 'broken.s3m'), buildBrokenHeaderS3m());
    const badRun = spawnSync('sh', [scriptPath, badIn, badOut], {
      cwd: dir,
      env: { ...process.env, PATH: pathEnv, NO_COLOR: '1' },
      encoding: 'utf8',
      timeout: 15_000,
    });
    const strangerScriptStopsOnUnreadable = badRun.status === 4 && !existsSync(badOut);

    const readme = readFileSync(join(repoRoot, 'README.md'), 'utf8');
    const sectionStart = readme.indexOf('## Command-line tool');
    if (sectionStart < 0) {
      return {
        strangerScriptGoldenOk,
        strangerScriptStopsOnUnreadable,
        readmeCommandsExecuted: 0,
        readmeCommandFailures: ['missing ## Command-line tool section in README.md'],
      };
    }
    const nextHeading = readme.indexOf('\n## ', sectionStart + 1);
    const section = nextHeading >= 0 ? readme.slice(sectionStart, nextHeading) : readme.slice(sectionStart);

    const commands: string[] = [];
    let inFence = false;
    for (const rawLine of section.split('\n')) {
      const line = rawLine.trim();
      if (line.startsWith('```')) {
        inFence = !inFence;
        continue;
      }
      if (inFence && line.startsWith('lighttracker ')) {
        commands.push(line);
      }
    }

    const readmeWork = join(dir, 'readme-work');
    mkdirSync(join(readmeWork, 'songs'), { recursive: true });
    writeFileSync(join(readmeWork, 'song.xm'), xm);
    writeFileSync(join(readmeWork, 'songs/a.xm'), xm);
    writeFileSync(join(readmeWork, 'songs/b.xm'), xm);

    const readmeCommandFailures: string[] = [];
    let readmeCommandsExecuted = 0;
    for (const cmdLine of commands) {
      const r = spawnSync('sh', ['-eu', '-c', cmdLine], {
        cwd: readmeWork,
        env: { ...process.env, PATH: pathEnv, NO_COLOR: '1' },
        encoding: 'utf8',
        timeout: 15_000,
      });
      readmeCommandsExecuted++;
      if (r.status !== 0) {
        readmeCommandFailures.push(`${cmdLine} -> exit ${String(r.status)}: ${r.stderr.trim()}`);
      }
    }

    return {
      strangerScriptGoldenOk,
      strangerScriptStopsOnUnreadable,
      readmeCommandsExecuted,
      readmeCommandFailures,
    };
  });
}
