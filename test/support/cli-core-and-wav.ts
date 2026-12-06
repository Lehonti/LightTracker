import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { EXPORT_BLOCK_FRAMES, renderSong } from '../../web/src/lib/export/render.ts';
import { CORPUS, writeCorpus } from './corpus.ts';
import { DEFAULT_LISTENING, encoderOf } from './export.ts';
import { installStaged } from './staging.ts';
import { getShippedHost, loadShippedWasmModule } from './wasm-host.ts';

const SAMPLE_GEN_SEED = 0x1357_9bdf;
const PINNED_WAV_DESCRIPTOR_SHA256 = '793a05f16ac7f0b07a8d19502692874aaa77b401af2c0ae0edc667e78e2b1247';

const FORBIDDEN_WAV_DEPS = new Set([
  'clap',
  'clap_builder',
  'clap_complete',
  'clap_mangen',
  'cpal',
  'crossterm',
  'termcolor',
  'owo-colors',
  'anstyle',
  'console',
  'colored',
  'ratatui',
  'rustyline',
  'trash',
  'serde',
  'serde_json',
  'rtrb',
  'rodio',
  'tokio',
  'reqwest',
  'ureq',
  'hyper',
  'rustls',
  'native-tls',
]);

const FORBIDDEN_CORE_DEPS = new Set([
  'clap',
  'clap_builder',
  'clap_complete',
  'clap_mangen',
  'argh',
  'lexopt',
  'cpal',
  'crossterm',
  'termcolor',
  'owo-colors',
  'anstyle',
  'anstream',
  'yansi',
  'nu-ansi-term',
  'ansi_term',
  'supports-color',
  'console',
  'colored',
  'ratatui',
  'rustyline',
  'trash',
  'signal-hook',
  'same-file',
  'rustix',
  'is-terminal',
  'atty',
  'rodio',
  'tokio',
  'reqwest',
  'ureq',
  'hyper',
  'rustls',
  'native-tls',
]);

const FORBIDDEN_CORE_SYMBOL_PATTERNS: readonly { readonly label: string; readonly regex: RegExp }[] = [
  { label: 'clap', regex: /\bclap\b/ },
  { label: 'argh/lexopt', regex: /\b(?:argh|lexopt)\b/ },
  { label: 'cpal', regex: /\bcpal\b/ },
  { label: 'crossterm', regex: /\bcrossterm\b/ },
  { label: 'termcolor', regex: /\btermcolor\b/ },
  { label: 'owo_colors', regex: /\bowo_colors\b/ },
  { label: 'anstyle/anstream', regex: /\b(?:anstyle|anstream)\b/ },
  { label: 'color crate', regex: /\b(?:colored|console|yansi|nu_ansi_term|ansi_term|supports_color)\b/ },
  { label: 'trash crate', regex: /\b(?:use\s+trash\b|extern\s+crate\s+trash\b|trash\s*::)/ },
  { label: 'std::env', regex: /\bstd\s*::\s*env\b/ },
  { label: 'env::*', regex: /\benv\s*::/ },
  { label: 'std::process', regex: /\bstd\s*::\s*process\b/ },
  { label: 'process::*', regex: /\bprocess\s*::/ },
  { label: 'ExitCode', regex: /\bExitCode\b/ },
  { label: 'IsTerminal', regex: /\bIsTerminal\b/ },
  { label: '.is_terminal()', regex: /\.\s*is_terminal\s*\(/ },
  { label: 'Stdin/Stdout/Stderr', regex: /\b(?:Stdin|Stdout|Stderr)\b/ },
  { label: 'io::stdin/stdout/stderr', regex: /\b(?:std\s*::\s*)?io\s*::\s*(?:stdin|stdout|stderr)\b/ },
  { label: 'stdin/stdout/stderr()', regex: /\b(?:stdin|stdout|stderr)\s*\(/ },
  { label: 'print/eprint macro', regex: /\b(?:print|println|eprint|eprintln|dbg)\s*!/ },
];

const FORBIDDEN_CORE_MULTILINE_PATTERNS: readonly { readonly label: string; readonly regex: RegExp }[] = [
  { label: 'grouped std::{env|process}', regex: /\bstd\s*::\s*\{[^}]*\b(?:env|process)\b/s },
  {
    label: 'grouped io::{stdin|stdout|stderr}',
    regex: /\bio\s*::\s*\{[^}]*\b(?:stdin|stdout|stderr|Stdin|Stdout|Stderr)\b/s,
  },
];

const FORBIDDEN_LOCK_OR_WAIT_PATTERNS: readonly { readonly label: string; readonly regex: RegExp }[] = [
  { label: 'Mutex', regex: /\bMutex\b/ },
  { label: 'RwLock', regex: /\bRwLock\b/ },
  { label: 'Condvar', regex: /\bCondvar\b/ },
  { label: 'Barrier', regex: /\bBarrier\b/ },
  { label: 'Once/OnceLock/LazyLock', regex: /\b(?:Once|OnceLock|LazyLock)\b/ },
  { label: 'mpsc', regex: /\bmpsc\b/ },
  { label: 'std::thread', regex: /\bthread\b/ },
  { label: 'sleep/park/yield/spin_loop', regex: /\b(?:sleep|park|park_timeout|yield_now|spin_loop)\b/ },
  {
    label: 'blocking method',
    regex: /\.\s*(?:lock|try_lock|wait|wait_while|wait_timeout|wait_timeout_while|recv|recv_timeout|join|call_once)\s*\(/,
  },
];

export interface WavCrateIsolationOptions {
  readonly repoRoot: string;
}

export interface WavCrateIsolationResult {
  readonly normalDependencies: readonly string[];
  readonly noStdVerified: boolean;
  readonly forbidUnsafeVerified: boolean;
  readonly wasmNoStdBuildOk: boolean;
  readonly forbiddenDependencyHits: readonly string[];
}

export interface WavQuantizerParityOptions {
  readonly repoRoot: string;
  readonly randomSamples: number;
  readonly seed: number;
}

export interface WavQuantizerParityResult {
  readonly randomSamplesChecked: number;
  readonly randomMismatches: number;
  readonly edgeCasesChecked: number;
  readonly edgeMismatches: number;
  readonly exactHalfCasesChecked: number;
  readonly exactHalfPositiveCount: number;
  readonly exactHalfNegativeCount: number;
  readonly exactHalfMismatches: number;
  readonly negativeZeroAdvancesRngAndReturnsZero: boolean;
  readonly nonFiniteRefused: boolean;
  readonly zeroSeedRefused: boolean;
}

export interface CorpusWavByteParityOptions {
  readonly repoRoot: string;
  readonly sampleRate: number;
}

export interface CorpusWavByteParityResult {
  readonly corpusCount: number;
  readonly mismatches: readonly string[];
  readonly headerFirstStreamingMatchesBuffered: boolean;
}

export interface CliCorePurityOptions {
  readonly repoRoot: string;
}

export interface CliCorePurityResult {
  readonly forbiddenDependencyHits: readonly string[];
  readonly forbiddenSymbolHits: readonly string[];
  readonly censusCatchesInjectedViolations: boolean;
  readonly descriptorSha256Matches: boolean;
  readonly stereoRangeMatchesEngine: boolean;
  readonly coreTestsPassedWithoutSpawning: boolean;
}

export interface AudioCallbackZeroAllocOptions {
  readonly repoRoot: string;
}

export interface AudioCallbackZeroAllocResult {
  readonly allocatedBytes: number;
  readonly deallocatedBytes: number;
  readonly sampleFormatsVerified: readonly string[];
  readonly ratesVerifiedHz: readonly number[];
  readonly consecutiveSongsVerified: number;
  readonly frameExactAt44100: boolean;
  readonly frameExactAt96000: boolean;
  readonly stereoSeparation50FromFrameZero: boolean;
  readonly trailingSilenceVerified: boolean;
  readonly lockOrWaitCensusHits: readonly string[];
  readonly lockCensusCatchesInjectedMutex: boolean;
}

function newestRustSourceMtimeMs(repoRoot: string): number {
  let newest = 0;
  for (const rel of [
    'Cargo.toml',
    'Cargo.lock',
    'rust-toolchain.toml',
    'deny.toml',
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

function ensureCorpus(repoRoot: string): string {
  const corpusDir = join(repoRoot, 'target/corpus');
  const existing = existsSync(corpusDir) ? readdirSync(corpusDir).length : 0;
  if (existing !== CORPUS.length) {
    writeCorpus(corpusDir);
  }
  return corpusDir;
}

export function ensureStagedTestBinary(
  repoRoot: string,
  packageName: string,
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
    packageName,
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
    throw new Error(`could not locate compiled test binary '${testName}' in package '${packageName}'`);
  }
  const verifyDir = join(repoRoot, 'target/verify-bins');
  mkdirSync(verifyDir, { recursive: true });
  installStaged(executable, stagedPath);
  return stagedPath;
}

function listNormalDependencies(repoRoot: string, packageName: string): readonly string[] {
  const tree = spawnSync(
    'cargo',
    ['tree', '--locked', '-p', packageName, '-e', 'normal', '--target', 'all', '--prefix', 'none'],
    { cwd: repoRoot, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 },
  );
  if (tree.status !== 0) {
    throw new Error(`cargo tree -p ${packageName} failed (${String(tree.status)}): ${tree.stderr.trim()}`);
  }
  return [
    ...new Set(
      tree.stdout
        .replaceAll('\r\n', '\n')
        .split('\n')
        .map((line) => (line.split(' (')[0] ?? '').trim())
        .filter((line) => line.length > 0),
    ),
  ].sort();
}

function crateNameOf(depLine: string): string {
  return (depLine.split(/\s+/)[0] ?? '').trim();
}

function stripRustTokens(src: string, stripStrings: boolean): string {
  const out: string[] = [];
  const len = src.length;
  let i = 0;

  while (i < len) {
    const ch = src[i] ?? '';
    const next = src[i + 1] ?? '';

    if (ch === '/' && next === '/') {
      i += 2;
      while (i < len && src[i] !== '\n') i += 1;
      continue;
    }

    if (ch === '/' && next === '*') {
      let depth = 1;
      i += 2;
      while (i < len && depth > 0) {
        if (src[i] === '/' && src[i + 1] === '*') {
          depth += 1;
          i += 2;
        } else if (src[i] === '*' && src[i + 1] === '/') {
          depth -= 1;
          i += 2;
        } else {
          if (src[i] === '\n') out.push('\n');
          i += 1;
        }
      }
      out.push(' ');
      continue;
    }

    const isPrefixedRaw = (ch === 'b' || ch === 'c') && next === 'r';
    if (ch === 'r' || isPrefixedRaw) {
      const tokenStart = i;
      let j = isPrefixedRaw ? i + 2 : i + 1;
      let hashes = 0;
      while (j < len && src[j] === '#') {
        hashes += 1;
        j += 1;
      }
      if (src[j] === '"') {
        j += 1;
        const closing = `"${'#'.repeat(hashes)}`;
        const end = src.indexOf(closing, j);
        if (end < 0) {
          i = len;
        } else {
          if (stripStrings) {
            const span = src.slice(j, end);
            for (let k = 0; k < span.length; k += 1) {
              if (span[k] === '\n') out.push('\n');
            }
          }
          i = end + closing.length;
        }
        out.push(stripStrings ? '""' : src.slice(tokenStart, i));
        continue;
      }
    }

    if (ch === '"' || ((ch === 'b' || ch === 'c') && next === '"')) {
      const tokenStart = i;
      i += ch === '"' ? 1 : 2;
      while (i < len) {
        const c = src[i] ?? '';
        if (c === '\\') {
          if (stripStrings && src[i + 1] === '\n') out.push('\n');
          i += 2;
          continue;
        }
        if (stripStrings && c === '\n') out.push('\n');
        i += 1;
        if (c === '"') break;
      }
      out.push(stripStrings ? '""' : src.slice(tokenStart, i));
      continue;
    }

    // Char literal (must not swallow lifetimes like 'a or 'static).
    if (ch === "'" || (ch === 'b' && next === "'")) {
      const tokenStart = i;
      const start = ch === "'" ? i : i + 1;
      const bodyStart = start + 1;
      if (src[bodyStart] === '\\') {
        let j = bodyStart + 2;
        while (j < len && src[j] !== "'" && src[j] !== '\n') j += 1;
        if (src[j] === "'") {
          i = j + 1;
          out.push(stripStrings ? "''" : src.slice(tokenStart, i));
          continue;
        }
      } else if (bodyStart + 1 < len && src[bodyStart] !== '\n') {
        const codeUnit = src.charCodeAt(bodyStart);
        const bodyWidth = codeUnit >= 0xd800 && codeUnit <= 0xdbff && bodyStart + 2 < len ? 2 : 1;
        if (src[bodyStart + bodyWidth] === "'") {
          i = bodyStart + bodyWidth + 1;
          out.push(stripStrings ? "''" : src.slice(tokenStart, i));
          continue;
        }
      }
    }

    out.push(ch);
    i += 1;
  }

  return out.join('');
}

function stripRustCommentsAndStrings(src: string): string {
  return stripRustTokens(src, true);
}

function stripRustComments(src: string): string {
  return stripRustTokens(src, false);
}

function scanRustCode(
  sourceLabel: string,
  rawSource: string,
  patterns: readonly { readonly label: string; readonly regex: RegExp }[],
  multilinePatterns: readonly { readonly label: string; readonly regex: RegExp }[] = [],
): readonly string[] {
  const code = stripRustCommentsAndStrings(rawSource);
  const hits: string[] = [];
  const lines = code.split('\n');
  for (let idx = 0; idx < lines.length; idx += 1) {
    const line = lines[idx] ?? '';
    for (const pat of patterns) {
      if (pat.regex.test(line)) {
        hits.push(`${sourceLabel}:${String(idx + 1)} [${pat.label}] ${line.trim()}`);
      }
    }
  }
  for (const pat of multilinePatterns) {
    const match = pat.regex.exec(code);
    if (match !== null) {
      const lineNo = code.slice(0, match.index).split('\n').length;
      hits.push(`${sourceLabel}:${String(lineNo)} [${pat.label}] ${match[0].replaceAll(/\s+/g, ' ').trim()}`);
    }
  }
  return hits;
}

function f32FromBits(bits: number): number {
  const buf = new ArrayBuffer(4);
  const view = new DataView(buf);
  view.setUint32(0, bits >>> 0, true);
  return view.getFloat32(0, true);
}

function nextXorshift32(state: number): number {
  let s = state >>> 0;
  s ^= s << 13;
  s ^= s >>> 17;
  s ^= s << 5;
  return s >>> 0;
}

function wasmQuantizeStream(samples: Float32Array): Int16Array {
  const pairCount = Math.ceil(samples.length / 2);
  const left = new Float32Array(pairCount);
  const right = new Float32Array(pairCount);
  for (let i = 0; i < pairCount; i += 1) {
    left[i] = samples[i * 2] ?? 0;
    right[i] = samples[i * 2 + 1] ?? 0;
  }
  const wav = encoderOf('wav', 48_000);
  let pcm: Uint8Array;
  try {
    pcm = wav.write(left, right);
    wav.finish();
  } finally {
    wav.free();
  }
  const view = new DataView(pcm.buffer, pcm.byteOffset, pcm.byteLength);
  const out = new Int16Array(samples.length);
  for (let i = 0; i < samples.length; i += 1) {
    out[i] = view.getInt16(i * 2, true);
  }
  return out;
}

function parseIntField(line: string, key: string): number {
  const match = new RegExp(`\\b${key}=(\\d+)\\b`).exec(line);
  if (match?.[1] === undefined) {
    throw new Error(`missing integer field '${key}' in line: ${line}`);
  }
  return Number(match[1]);
}

function parseStringField(line: string, key: string): string {
  const match = new RegExp(`\\b${key}=([^\\s]+)`).exec(line);
  if (match?.[1] === undefined) {
    throw new Error(`missing string field '${key}' in line: ${line}`);
  }
  return match[1];
}

export function verifyWavCrateIsolation(options: WavCrateIsolationOptions): WavCrateIsolationResult {
  const { repoRoot } = options;
  const normalDependencies = listNormalDependencies(repoRoot, 'lighttracker-wav');
  const forbiddenDependencyHits = normalDependencies.filter((line) => FORBIDDEN_WAV_DEPS.has(crateNameOf(line)));

  const libRsPath = join(repoRoot, 'crates/lighttracker-wav/src/lib.rs');
  const libCode = stripRustCommentsAndStrings(readFileSync(libRsPath, 'utf8'));
  const noStdVerified = /#!\s*\[\s*no_std\s*\]/.test(libCode);
  const forbidUnsafeVerified = /#!\s*\[\s*forbid\s*\(\s*unsafe_code\s*\)\s*\]/.test(libCode);

  const wasmBuild = spawnSync(
    'cargo',
    ['build', '--locked', '-p', 'lighttracker-wav', '--target', 'wasm32v1-none'],
    { cwd: repoRoot, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 },
  );

  return {
    normalDependencies,
    noStdVerified,
    forbidUnsafeVerified,
    wasmNoStdBuildOk: wasmBuild.status === 0,
    forbiddenDependencyHits,
  };
}

export function runWavQuantizerParityCheck(options: WavQuantizerParityOptions): WavQuantizerParityResult {
  const { repoRoot, randomSamples, seed } = options;
  const binPath = ensureStagedTestBinary(repoRoot, 'lighttracker-cli-core', 'wav_parity', ['--profile', 'program'], 'wav_parity');
  const res = spawnSync(binPath, ['--quantizer-check', String(randomSamples), String(seed)], {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  if (res.status !== 0) {
    throw new Error(`wav_parity --quantizer-check failed (${String(res.status)}):\n${res.stderr}`);
  }

  let summaryLine: string | undefined;
  let randomB64: string | undefined;
  const edgeRows: { readonly bits: number; readonly rustQ: number }[] = [];
  const halfRows: {
    readonly bits: number;
    readonly u1: number;
    readonly u2: number;
    readonly isPos: boolean;
    readonly rustQ: number;
  }[] = [];

  for (const rawLine of res.stdout.replaceAll('\r\n', '\n').split('\n')) {
    const line = rawLine.trim();
    if (line.startsWith('QUANTIZER_SUMMARY ')) {
      summaryLine = line;
    } else if (line.startsWith('EDGE ')) {
      const parts = line.split(' ');
      edgeRows.push({
        bits: Number.parseInt(parts[1] ?? '0', 16) >>> 0,
        rustQ: Number(parts[2] ?? '0'),
      });
    } else if (line.startsWith('HALF ')) {
      const parts = line.split(' ');
      halfRows.push({
        bits: Number.parseInt(parts[1] ?? '0', 16) >>> 0,
        u1: Number.parseInt(parts[2] ?? '0', 16) >>> 0,
        u2: Number.parseInt(parts[3] ?? '0', 16) >>> 0,
        isPos: parts[4] === '1',
        rustQ: Number(parts[5] ?? '0'),
      });
    } else if (line.startsWith('RANDOM_I16_B64 ')) {
      randomB64 = line.slice('RANDOM_I16_B64 '.length);
    }
  }

  if (summaryLine === undefined || randomB64 === undefined) {
    throw new Error('wav_parity --quantizer-check did not emit expected summary and sample stream');
  }

  const rawBytes = Buffer.from(randomB64, 'base64');
  if (rawBytes.byteLength !== randomSamples * 2) {
    throw new Error(`expected ${String(randomSamples * 2)} bytes of i16 samples, got ${String(rawBytes.byteLength)}`);
  }
  const view = new DataView(rawBytes.buffer, rawBytes.byteOffset, rawBytes.byteLength);
  let sampleState = SAMPLE_GEN_SEED;
  const randomInput = new Float32Array(randomSamples);
  for (let i = 0; i < randomSamples; i += 1) {
    sampleState = nextXorshift32(sampleState);
    const bits24 = (sampleState | 0) >> 8;
    randomInput[i] = Math.fround(bits24 / 4_194_304);
  }
  const wasmRandom = wasmQuantizeStream(randomInput);
  let randomMismatches = 0;
  for (let i = 0; i < randomSamples; i += 1) {
    if (wasmRandom[i] !== view.getInt16(i * 2, true)) {
      randomMismatches += 1;
    }
  }

  const edgeInput = Float32Array.from(edgeRows, (row) => f32FromBits(row.bits));
  const wasmEdge = wasmQuantizeStream(edgeInput);
  let edgeMismatches = 0;
  for (let i = 0; i < edgeRows.length; i += 1) {
    if (wasmEdge[i] !== edgeRows[i]?.rustQ) {
      edgeMismatches += 1;
    }
  }

  let exactHalfPositiveCount = 0;
  let exactHalfNegativeCount = 0;
  let exactHalfMismatches = 0;
  for (const row of halfRows) {
    const sampleVal = f32FromBits(row.bits);
    const ditherVal = (row.u1 + row.u2) / 2 ** 32 - 1;
    const preRound = sampleVal * 32_768 + ditherVal;
    const isExactHalf = Number.isInteger(preRound * 2) && !Number.isInteger(preRound);
    const signMatches = row.isPos ? preRound > 0 : preRound < 0;
    const expectedQ = Math.max(-32_768, Math.min(32_767, Math.floor(preRound + 0.5)));
    if (!isExactHalf || !signMatches || row.rustQ !== expectedQ) {
      exactHalfMismatches += 1;
    }
    if (preRound > 0) exactHalfPositiveCount += 1;
    else exactHalfNegativeCount += 1;
  }

  let wasmNonFiniteRefused = true;
  for (const bad of [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
    const enc = encoderOf('wav', 48_000);
    let threw = false;
    try {
      enc.write(Float32Array.of(bad), Float32Array.of(0));
    } catch {
      threw = true;
    } finally {
      enc.free();
    }
    if (!threw) wasmNonFiniteRefused = false;
  }

  return {
    randomSamplesChecked: randomSamples,
    randomMismatches,
    edgeCasesChecked: edgeRows.length,
    edgeMismatches,
    exactHalfCasesChecked: halfRows.length,
    exactHalfPositiveCount,
    exactHalfNegativeCount,
    exactHalfMismatches,
    negativeZeroAdvancesRngAndReturnsZero: parseIntField(summaryLine, 'neg_zero_ok') === 1,
    nonFiniteRefused: parseIntField(summaryLine, 'non_finite_ok') === 1 && wasmNonFiniteRefused,
    zeroSeedRefused: parseIntField(summaryLine, 'zero_seed_ok') === 1,
  };
}

export async function runCorpusWavByteParityCheck(
  options: CorpusWavByteParityOptions,
): Promise<CorpusWavByteParityResult> {
  const { repoRoot, sampleRate } = options;
  const corpusDir = ensureCorpus(repoRoot);
  await loadShippedWasmModule();

  const binPath = ensureStagedTestBinary(repoRoot, 'lighttracker-cli-core', 'wav_parity', ['--profile', 'program'], 'wav_parity');
  const res = spawnSync(binPath, ['--corpus-wav', corpusDir, String(sampleRate)], {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  });
  if (res.status !== 0) {
    throw new Error(`wav_parity --corpus-wav failed (${String(res.status)}):\n${res.stderr}`);
  }

  const rustByFile = new Map<string, { readonly byteLen: number; readonly sha256: string; readonly streamingEq: boolean }>();
  for (const rawLine of res.stdout.replaceAll('\r\n', '\n').split('\n')) {
    const line = rawLine.trim();
    if (!line.startsWith('CORPUS ')) continue;
    const parts = line.split(' ');
    const name = parts[1];
    const byteLen = Number(parts[2] ?? '0');
    const sha256 = parts[3] ?? '';
    const streamingEq = parts[4] === '1';
    if (name !== undefined) {
      rustByFile.set(name, { byteLen, sha256, streamingEq });
    }
  }

  const host = getShippedHost();
  const mismatches: string[] = [];
  let headerFirstStreamingMatchesBuffered = rustByFile.size === CORPUS.length;

  for (const entry of CORPUS) {
    const rustRec = rustByFile.get(entry.fileName);
    if (rustRec === undefined) {
      mismatches.push(`${entry.fileName}: missing from Rust wav_parity output`);
      headerFirstStreamingMatchesBuffered = false;
      continue;
    }
    if (!rustRec.streamingEq) {
      headerFirstStreamingMatchesBuffered = false;
      mismatches.push(`${entry.fileName}: header-first streaming differed from buffered odd-chunk render`);
    }

    const opened = host.openSong(entry.bytes());
    if (!opened.ok) {
      mismatches.push(`${entry.fileName}: shipped host openSong failed (${opened.error.kind})`);
      continue;
    }
    const encoder = encoderOf('wav', sampleRate);
    try {
      const rendered = renderSong(opened.value, sampleRate, EXPORT_BLOCK_FRAMES, encoder, () => {}, DEFAULT_LISTENING);
      const wavBuf = Buffer.from(await rendered.file.arrayBuffer());
      const pageSha = createHash('sha256').update(wavBuf).digest('hex');
      if (wavBuf.byteLength !== rustRec.byteLen || pageSha !== rustRec.sha256) {
        mismatches.push(
          `${entry.fileName}: byte/hash mismatch (page len=${String(wavBuf.byteLength)} sha=${pageSha}, rust len=${String(rustRec.byteLen)} sha=${rustRec.sha256})`,
        );
      }
    } finally {
      encoder.free();
      opened.value.free();
    }
  }

  return {
    corpusCount: CORPUS.length,
    mismatches,
    headerFirstStreamingMatchesBuffered,
  };
}

export function verifyCliCorePurityAndContracts(options: CliCorePurityOptions): CliCorePurityResult {
  const { repoRoot } = options;
  const normalDeps = listNormalDependencies(repoRoot, 'lighttracker-cli-core');
  const forbiddenDependencyHits = normalDeps.filter((line) => FORBIDDEN_CORE_DEPS.has(crateNameOf(line)));

  const srcDir = join(repoRoot, 'crates/lighttracker-cli-core/src');
  const forbiddenSymbolHits: string[] = [];
  for (const rel of readdirSync(srcDir, { recursive: true, encoding: 'utf8' })) {
    if (!rel.endsWith('.rs')) continue;
    const abs = join(srcDir, rel);
    const content = readFileSync(abs, 'utf8');
    forbiddenSymbolHits.push(
      ...scanRustCode(
        `crates/lighttracker-cli-core/src/${rel}`,
        content,
        FORBIDDEN_CORE_SYMBOL_PATTERNS,
        FORBIDDEN_CORE_MULTILINE_PATTERNS,
      ),
    );
  }

  const injectedSamples = [
    'use clap::Parser;',
    'use cpal::traits::HostTrait;',
    'fn leak() { let _ = std::env::var("NO_COLOR"); }',
    'use std::{\n    env,\n    process,\n};',
    'fn leak() { let _ = env::vars(); }',
    'fn leak() -> std::process::ExitCode { std::process::ExitCode::SUCCESS }',
    'use std::io::{self, stdout as out};\nfn leak() { let _ = out(); }',
    'fn leak() { let _ = std::io::stdout().is_terminal(); }',
    'fn leak() { println!("hi"); }',
    'fn leak() { eprintln!("err"); }',
    'fn leak() { let _ = stdin(); }',
    'use owo_colors::OwoColorize;',
    'use console::Term;',
    'use trash::delete;',
  ];
  const allMutantsCaught = injectedSamples.every(
    (snippet) =>
      scanRustCode('mutant.rs', snippet, FORBIDDEN_CORE_SYMBOL_PATTERNS, FORBIDDEN_CORE_MULTILINE_PATTERNS).length > 0,
  );
  const cleanControlClean =
    scanRustCode(
      'control.rs',
      [
        '// clap cpal std::env std::process println! IsTerminal',
        '/* outer /* nested std::env::var("X") */ use clap::Parser; */',
        'const NOTE: &str = "std::io::stdout()";',
        'const RAW: &str = r#"use std::{env, process}; println!("x");"#;',
        'let stdout_is_terminal = false;',
      ].join('\n'),
      FORBIDDEN_CORE_SYMBOL_PATTERNS,
      FORBIDDEN_CORE_MULTILINE_PATTERNS,
    ).length === 0;
  const censusCatchesInjectedViolations = allMutantsCaught && cleanControlClean;

  const descriptorCode = stripRustComments(readFileSync(join(srcDir, 'descriptor.rs'), 'utf8'));
  const descriptorSha256Matches = descriptorCode.includes(`"${PINNED_WAV_DESCRIPTOR_SHA256}"`);
  const schemaCode = stripRustCommentsAndStrings(readFileSync(join(srcDir, 'schema.rs'), 'utf8'));
  const stereoRangeMatchesEngine =
    schemaCode.includes('STEREO_SEPARATION_LEAST') &&
    schemaCode.includes('STEREO_SEPARATION_MOST') &&
    schemaCode.includes('STEREO_SEPARATION_NEUTRAL');

  const coreUseCasesSrc = readFileSync(
    join(repoRoot, 'crates/lighttracker-cli-core/tests/core_use_cases.rs'),
    'utf8',
  );
  const deltaContractsSrc = readFileSync(
    join(repoRoot, 'crates/lighttracker-cli-core/tests/delta_contracts.rs'),
    'utf8',
  );
  const spawnPatterns = [
    { label: 'Command', regex: /\bCommand\b/ },
    { label: 'std::process', regex: /\bstd\s*::\s*process\b/ },
  ];
  const coreTestsSpawnFree =
    scanRustCode('core_use_cases.rs', coreUseCasesSrc, spawnPatterns).length === 0 &&
    scanRustCode('delta_contracts.rs', deltaContractsSrc, spawnPatterns).length === 0;

  const coreTestRun = spawnSync(
    'cargo',
    [
      'test',
      '--locked',
      '-p',
      'lighttracker-cli-core',
      '--lib',
      '--test',
      'core_use_cases',
      '--test',
      'delta_contracts',
    ],
    { cwd: repoRoot, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 },
  );

  return {
    forbiddenDependencyHits,
    forbiddenSymbolHits,
    censusCatchesInjectedViolations,
    descriptorSha256Matches,
    stereoRangeMatchesEngine,
    coreTestsPassedWithoutSpawning: coreTestsSpawnFree && coreTestRun.status === 0,
  };
}

export function runAudioCallbackZeroAllocAndParity(
  options: AudioCallbackZeroAllocOptions,
): AudioCallbackZeroAllocResult {
  const { repoRoot } = options;
  ensureCorpus(repoRoot);

  const callbackSrc = readFileSync(join(repoRoot, 'crates/lighttracker-transport/src/audio_callback.rs'), 'utf8');
  const lockOrWaitCensusHits = scanRustCode(
    'crates/lighttracker-transport/src/audio_callback.rs',
    callbackSrc,
    FORBIDDEN_LOCK_OR_WAIT_PATTERNS,
  );
  const lockCensusCatchesInjectedMutex =
    [
      'use std::sync::Mutex; fn cb(m: &Mutex<u32>) { let _g = m.lock(); }',
      'use std::sync::Once; fn cb(o: &Once) { o.call_once(|| {}); }',
      'fn cb() { core::hint::spin_loop(); }',
    ].every((snippet) => scanRustCode('mutant_callback.rs', snippet, FORBIDDEN_LOCK_OR_WAIT_PATTERNS).length > 0) &&
    scanRustCode('clean_callback.rs', '// Mutex RwLock Condvar sleep Once spin_loop\nlet ok = true;', FORBIDDEN_LOCK_OR_WAIT_PATTERNS)
      .length === 0;

  const binPath = ensureStagedTestBinary(
    repoRoot,
    'lighttracker-cli-core',
    'audio_callback_zero_alloc',
    ['--profile', 'program'],
    'audio_callback_zero_alloc',
  );
  const res = spawnSync(binPath, [], {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
  const output = `${res.stdout}${res.stderr}`.trim();
  if (res.status !== 0) {
    throw new Error(`audio_callback_zero_alloc failed (${String(res.status)}):\n${output}`);
  }

  const line = output
    .replaceAll('\r\n', '\n')
    .split('\n')
    .find((l) => l.startsWith('AUDIO_CALLBACK_ZERO_ALLOC '));
  if (line === undefined) {
    throw new Error(`missing AUDIO_CALLBACK_ZERO_ALLOC summary line:\n${output}`);
  }

  const formats = parseStringField(line, 'formats').split(',');
  const rates = parseStringField(line, 'rates')
    .split(',')
    .map((r) => Number(r));

  return {
    allocatedBytes: parseIntField(line, 'allocated'),
    deallocatedBytes: parseIntField(line, 'deallocated'),
    sampleFormatsVerified: formats,
    ratesVerifiedHz: rates,
    consecutiveSongsVerified: parseIntField(line, 'songs'),
    frameExactAt44100: parseIntField(line, 'frame_exact_44100') === 1,
    frameExactAt96000: parseIntField(line, 'frame_exact_96000') === 1,
    stereoSeparation50FromFrameZero: parseIntField(line, 'stereo_sep_50') === 1,
    trailingSilenceVerified: parseIntField(line, 'trailing_silence') === 1,
    lockOrWaitCensusHits,
    lockCensusCatchesInjectedMutex,
  };
}
