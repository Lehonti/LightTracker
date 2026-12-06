import { spawnSync } from 'node:child_process';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { generateWorkletParityOracle } from './worklet-parity-oracle.ts';
import { writeCorpus } from './corpus.ts';
import { installStaged } from './staging.ts';

const FORBIDDEN_TOOLKIT_DEPS = new Set([
  'gtk4',
  'gtk4-sys',
  'glib',
  'glib-sys',
  'gio',
  'gio-sys',
  'gdk4',
  'gdk4-sys',
  'gsk4',
  'gsk4-sys',
  'pango',
  'pango-sys',
  'cairo-rs',
  'cairo-sys-rs',
  'graphene-rs',
  'graphene-sys',
  'libadwaita',
  'libadwaita-sys',
  'relm4',
  'iced',
  'eframe',
  'egui',
  'winit',
  'tauri',
]);

const FORBIDDEN_APP_EXTRA_DEPS = new Set(['cpal', 'souvlaki', 'zbus', 'async-channel']);

const FORBIDDEN_APP_SHARED_CELL_PATTERNS: readonly { readonly label: string; readonly regex: RegExp }[] = [
  { label: 'RefCell', regex: /\bRefCell\b/ },
  { label: 'Cell<', regex: /\bCell\s*</ },
  { label: 'Mutex', regex: /\bMutex\b/ },
  { label: 'RwLock', regex: /\bRwLock\b/ },
  { label: 'thread_local', regex: /\bthread_local\b/ },
  { label: 'OnceCell', regex: /\bOnceCell\b/ },
  { label: 'OnceLock', regex: /\bOnceLock\b/ },
  { label: 'LazyLock', regex: /\bLazyLock\b/ },
  { label: 'static mut', regex: /\bstatic\s+mut\b/ },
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

const OS_CFG_REGEX = /\bcfg!?\s*\([^)]*\b(?:target_|unix|windows)\b|\bstd\s*::\s*os\s*::/;
const ALLOWED_OS_CFG_FILES = new Set(['crates/lighttracker-transport/src/cpal_adapter.rs']);

const SINGLE_OWNER_AUDIO_DEFINITIONS: readonly {
  readonly label: string;
  readonly regex: RegExp;
  readonly owner: string;
}[] = [
  { label: 'struct CallbackCore', regex: /\bpub\s+struct\s+CallbackCore\b/, owner: 'crates/lighttracker-transport/src/audio_callback.rs' },
  { label: 'trait AudioOutputPort', regex: /\bpub\s+trait\s+AudioOutputPort\b/, owner: 'crates/lighttracker-transport/src/ports.rs' },
  { label: 'trait AudioStreamHandle', regex: /\bpub\s+trait\s+AudioStreamHandle\b/, owner: 'crates/lighttracker-transport/src/ports.rs' },
  { label: 'enum AudioOpenError', regex: /\bpub\s+enum\s+AudioOpenError\b/, owner: 'crates/lighttracker-transport/src/ports.rs' },
  { label: 'struct RecordingAudioOutput', regex: /\bpub\s+struct\s+RecordingAudioOutput\b/, owner: 'crates/lighttracker-transport/src/recording.rs' },
  { label: 'struct CpalAudioOutput', regex: /\bpub\s+struct\s+CpalAudioOutput\b/, owner: 'crates/lighttracker-transport/src/cpal_adapter.rs' },
  { label: 'struct NativeTransport', regex: /\bpub\s+struct\s+NativeTransport\b/, owner: 'crates/lighttracker-transport/src/transport.rs' },
  { label: 'fn quantize', regex: /\bpub\s+fn\s+quantize\b/, owner: 'crates/lighttracker-wav/src/pcm16.rs' },
];

export interface IsolationAndSharingOptions {
  readonly repoRoot: string;
}

export interface IsolationAndSharingResult {
  readonly transportToolkitHits: readonly string[];
  readonly appToolkitHits: readonly string[];
  readonly appSharedCellHits: readonly string[];
  readonly engineDependencies: readonly string[];
  readonly duplicateAudioDefinitionHits: readonly string[];
  readonly disallowedOsCfgHits: readonly string[];
  readonly windowsCheckEngineOk: boolean;
  readonly windowsCheckTransportOk: boolean;
  readonly windowsCheckAppOk: boolean;
}

export interface WorkletProtocolParityOptions {
  readonly repoRoot: string;
  readonly seededWalkCount: number;
}

export interface WorkletProtocolParityResult {
  readonly corpusEntriesTested: number;
  readonly scriptedReportsMatched: boolean;
  readonly delayedLoadReportsMatched: boolean;
  readonly delayedLoadLeadingQuantaExactZero: boolean;
  readonly seededWalksChecked: number;
  readonly seededWalkMismatches: number;
  readonly staleProcessorSourceRefused: boolean;
  readonly staleImportedFileRefused: boolean;
  readonly withheldReportDetected: boolean;
}

export interface TransportAudioProofsOptions {
  readonly repoRoot: string;
}

export interface TransportAudioProofsResult {
  readonly songsLoadedWhilePlaying: number;
  readonly allocatedBytes: number;
  readonly deallocatedBytes: number;
  readonly lockOrWaitCensusHits: readonly string[];
  readonly rateRecoveryWithinOneTick: boolean;
  readonly stereoAt60FromFrameZero: boolean;
  readonly stereoChangedMidSongExact: boolean;
  readonly stereoPersistedToSecondSongExact: boolean;
  readonly stereoPreservedAcrossRateChange: boolean;
  readonly interpolationFromFrameZeroExact: boolean;
  readonly interpolationChangedMidSongExact: boolean;
  readonly interpolationPersistedToSecondSongExact: boolean;
  readonly modFilterFromFrameZeroExact: boolean;
  readonly modFilterChangedMidSongExact: boolean;
  readonly modFilterPersistedToSecondSongExact: boolean;
  readonly laterSongLoadedExact: boolean;
  readonly missingSongPlaysFirst: boolean;
  readonly playAsOpenmptExact: boolean;
}

function runCmd(
  cwd: string,
  command: string,
  args: readonly string[],
  envOverrides?: Readonly<Record<string, string>>,
): { readonly status: number | null; readonly stdout: string; readonly stderr: string } {
  const res = spawnSync(command, [...args], {
    cwd,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: envOverrides === undefined ? process.env : { ...process.env, ...envOverrides },
  });
  if (res.error !== undefined) {
    return { status: res.status, stdout: '', stderr: res.error.message };
  }
  return { status: res.status, stdout: res.stdout, stderr: res.stderr };
}

function stripRustCommentsAndStrings(source: string): string {
  const chars = Array.from(source);
  const out: string[] = Array.from(source, (ch) => (ch === '\n' ? '\n' : ' '));
  let i = 0;
  let blockCommentDepth = 0;
  while (i < chars.length) {
    const ch = chars[i];
    const next = chars[i + 1];
    if (blockCommentDepth > 0) {
      if (ch === '/' && next === '*') {
        blockCommentDepth++;
        i += 2;
      } else if (ch === '*' && next === '/') {
        blockCommentDepth--;
        i += 2;
      } else {
        i++;
      }
      continue;
    }
    if (ch === '/' && next === '/') {
      while (i < chars.length && chars[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && next === '*') {
      blockCommentDepth = 1;
      i += 2;
      continue;
    }
    if (ch === "'") {
      if (next === '\\') {
        let j = i + 2;
        while (j < chars.length && j - i <= 14 && chars[j] !== '\n' && chars[j] !== "'") {
          j++;
        }
        if (chars[j] === "'") {
          i = j + 1;
          continue;
        }
      } else if (next !== undefined && next !== '\n' && chars[i + 2] === "'") {
        i += 3;
        continue;
      }
    }
    if (ch === '"') {
      i++;
      while (i < chars.length) {
        if (chars[i] === '\\') {
          i += 2;
          continue;
        }
        if (chars[i] === '"') {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === 'r' && (next === '"' || next === '#')) {
      let hashes = 0;
      let j = i + 1;
      while (j < chars.length && chars[j] === '#') {
        hashes++;
        j++;
      }
      if (chars[j] === '"') {
        i = j + 1;
        while (i < chars.length) {
          if (chars[i] === '"') {
            let match = true;
            for (let k = 0; k < hashes; k++) {
              if (chars[i + 1 + k] !== '#') {
                match = false;
                break;
              }
            }
            if (match) {
              i += 1 + hashes;
              break;
            }
          }
          i++;
        }
        continue;
      }
    }
    if (ch !== undefined) out[i] = ch;
    i++;
  }
  return out.join('');
}

function listRsFiles(repoRoot: string, relDir: string): readonly string[] {
  const absDir = join(repoRoot, relDir);
  if (!existsSync(absDir)) return [];
  const results: string[] = [];
  for (const entry of readdirSync(absDir, { recursive: true, encoding: 'utf8' })) {
    const rel = `${relDir}/${entry.replaceAll('\\', '/')}`;
    if (rel.endsWith('.rs') && statSync(join(repoRoot, rel)).isFile()) {
      results.push(rel);
    }
  }
  return results.sort();
}

function cargoNormalDeps(repoRoot: string, pkg: string, extraArgs: readonly string[]): readonly string[] {
  const res = runCmd(repoRoot, 'cargo', [
    'tree',
    '--locked',
    '-p',
    pkg,
    '-e',
    'normal',
    '--prefix',
    'none',
    ...extraArgs,
  ]);
  if (res.status !== 0) {
    throw new Error(`cargo tree -p ${pkg} failed (${String(res.status)}): ${res.stderr.trim()}`);
  }
  return [
    ...new Set(
      res.stdout
        .replaceAll('\r\n', '\n')
        .split('\n')
        .map((line) => (line.split(' (')[0] ?? '').trim())
        .filter((line) => line.length > 0),
    ),
  ].sort();
}

function latestMtimeMs(paths: readonly string[]): number {
  let latest = 0;
  for (const p of paths) {
    if (!existsSync(p)) continue;
    const st = statSync(p);
    if (st.mtimeMs > latest) latest = st.mtimeMs;
  }
  return latest;
}

function ensureStagedTestBinary(
  repoRoot: string,
  pkg: string,
  testName: string,
  stagedName: string,
  watchDirs: readonly string[],
): string {
  const stagedPath = join(repoRoot, 'target/verify-bins', stagedName);
  const watchedFiles = [join(repoRoot, 'Cargo.toml'), join(repoRoot, 'Cargo.lock')];
  for (const dir of watchDirs) {
    for (const rel of listRsFiles(repoRoot, dir)) {
      watchedFiles.push(join(repoRoot, rel));
    }
    const manifest = join(repoRoot, dir, 'Cargo.toml');
    if (existsSync(manifest)) watchedFiles.push(manifest);
  }
  if (existsSync(stagedPath) && statSync(stagedPath).mtimeMs >= latestMtimeMs(watchedFiles)) {
    return stagedPath;
  }
  const args = [
    'test',
    '--locked',
    '-p',
    pkg,
    '--test',
    testName,
    '--profile',
    'program',
    '--no-run',
    '--message-format=json',
  ];
  const res = runCmd(repoRoot, 'cargo', args);
  if (res.status !== 0) {
    throw new Error(`cargo ${args.join(' ')} failed (${String(res.status)}):\n${res.stdout}\n${res.stderr}`);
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
    throw new Error(`could not locate compiled test binary for '${pkg}::${testName}'`);
  }
  mkdirSync(dirname(stagedPath), { recursive: true });
  installStaged(executable, stagedPath);
  return stagedPath;
}

function parseJsonSummaryLine(stdout: string, prefix: string): Record<string, unknown> {
  for (const line of stdout.replaceAll('\r\n', '\n').split('\n')) {
    if (line.startsWith(prefix)) {
      const parsed: unknown = JSON.parse(line.slice(prefix.length));
      if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
        throw new Error(`summary JSON after '${prefix}' is not a JSON object`);
      }
      return parsed as Record<string, unknown>;
    }
  }
  throw new Error(`missing summary prefix '${prefix}' in stdout:\n${stdout}`);
}

function readNum(obj: Readonly<Record<string, unknown>>, key: string): number {
  const value = obj[key];
  if (typeof value !== 'number') {
    throw new Error(`summary field '${key}' expected number, got ${typeof value}`);
  }
  return value;
}

function readBool(obj: Readonly<Record<string, unknown>>, key: string): boolean {
  const value = obj[key];
  if (typeof value !== 'boolean') {
    throw new Error(`summary field '${key}' expected boolean, got ${typeof value}`);
  }
  return value;
}

export function verifyTransportAndAppIsolationAndSharing(
  options: IsolationAndSharingOptions,
): IsolationAndSharingResult {
  const { repoRoot } = options;

  const transportDeps = cargoNormalDeps(repoRoot, 'lighttracker-transport', ['--target', 'all', '--all-features']);
  const transportToolkitHits = transportDeps.filter((dep) => {
    const name = dep.split(' ')[0] ?? '';
    return FORBIDDEN_TOOLKIT_DEPS.has(name);
  });

  const appDeps = cargoNormalDeps(repoRoot, 'lighttracker-app', ['--target', 'all', '--all-features']);
  const appToolkitHits = appDeps.filter((dep) => {
    const name = dep.split(' ')[0] ?? '';
    return FORBIDDEN_TOOLKIT_DEPS.has(name) || FORBIDDEN_APP_EXTRA_DEPS.has(name);
  });

  const appSharedCellHits: string[] = [];
  for (const rel of listRsFiles(repoRoot, 'crates/lighttracker-app/src')) {
    const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
    const lines = stripped.split('\n');
    for (const [idx, line] of lines.entries()) {
      for (const pat of FORBIDDEN_APP_SHARED_CELL_PATTERNS) {
        if (pat.regex.test(line)) {
          appSharedCellHits.push(`${rel}:${String(idx + 1)} (${pat.label})`);
        }
      }
    }
  }

  const engineDependencies = cargoNormalDeps(repoRoot, 'lighttracker-engine', ['--target', 'all', '--all-features']);

  const duplicateAudioDefinitionHits: string[] = [];
  const allCrateSrcFiles: string[] = [];
  const cratesRoot = join(repoRoot, 'crates');
  for (const entry of readdirSync(cratesRoot, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    allCrateSrcFiles.push(...listRsFiles(repoRoot, `crates/${entry.name}/src`));
  }
  for (const def of SINGLE_OWNER_AUDIO_DEFINITIONS) {
    const owners: string[] = [];
    for (const rel of allCrateSrcFiles) {
      const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
      if (def.regex.test(stripped)) owners.push(rel);
    }
    if (owners.length !== 1 || owners[0] !== def.owner) {
      duplicateAudioDefinitionHits.push(
        `${def.label}: expected [${def.owner}], found [${owners.join(', ')}]`,
      );
    }
  }

  const disallowedOsCfgHits: string[] = [];
  for (const dir of ['crates/lighttracker-transport', 'crates/lighttracker-app']) {
    for (const rel of listRsFiles(repoRoot, dir)) {
      if (ALLOWED_OS_CFG_FILES.has(rel)) continue;
      const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
      const lines = stripped.split('\n');
      for (const [idx, line] of lines.entries()) {
        if (OS_CFG_REGEX.test(line)) {
          disallowedOsCfgHits.push(`${rel}:${String(idx + 1)}`);
        }
      }
    }
  }

  const winEngine = runCmd(repoRoot, 'cargo', [
    'check',
    '--locked',
    '--target',
    'x86_64-pc-windows-gnu',
    '-p',
    'lighttracker-engine',
  ]);
  const winTransport = runCmd(repoRoot, 'cargo', [
    'check',
    '--locked',
    '--target',
    'x86_64-pc-windows-gnu',
    '-p',
    'lighttracker-transport',
    '--all-features',
  ]);
  const winApp = runCmd(repoRoot, 'cargo', [
    'check',
    '--locked',
    '--target',
    'x86_64-pc-windows-gnu',
    '-p',
    'lighttracker-app',
  ]);

  return {
    transportToolkitHits,
    appToolkitHits,
    appSharedCellHits,
    engineDependencies,
    duplicateAudioDefinitionHits,
    disallowedOsCfgHits,
    windowsCheckEngineOk: winEngine.status === 0,
    windowsCheckTransportOk: winTransport.status === 0,
    windowsCheckAppOk: winApp.status === 0,
  };
}

interface RawWorkletParitySummary {
  readonly corpusEntriesTested: number;
  readonly hashedFilesVerified: number;
  readonly scriptedReports: number;
  readonly delayedLoadReports: number;
  readonly delayedLoadLeadingQuantaExactZero: boolean;
  readonly seededWalksChecked: number;
  readonly seededWalkMismatches: number;
}

export async function runWorkletProtocolParityCheck(
  options: WorkletProtocolParityOptions,
): Promise<WorkletProtocolParityResult> {
  const { repoRoot, seededWalkCount } = options;
  const oraclePath = join(repoRoot, 'target/worklet-parity/oracle.json');
  const doc = await generateWorkletParityOracle({ repoRoot, outPath: oraclePath, seededWalkCount });

  const binPath = ensureStagedTestBinary(
    repoRoot,
    'lighttracker-transport',
    'worklet_parity',
    'worklet_parity',
    ['crates/lighttracker-engine', 'crates/lighttracker-transport'],
  );

  const mainRun = runCmd(repoRoot, binPath, [], {
    LIGHTTRACKER_PARITY_ORACLE: oraclePath,
    LIGHTTRACKER_PARITY_REPO_ROOT: repoRoot,
    LIGHTTRACKER_PARITY_CORPUS_DIR: join(repoRoot, 'target/corpus'),
  });
  if (mainRun.status !== 0) {
    throw new Error(`worklet_parity failed (${String(mainRun.status)}):\n${mainRun.stdout}\n${mainRun.stderr}`);
  }
  const rawSummary = parseJsonSummaryLine(mainRun.stdout, 'WORKLET_PARITY_SUMMARY=');
  const summary: RawWorkletParitySummary = {
    corpusEntriesTested: readNum(rawSummary, 'corpusEntriesTested'),
    hashedFilesVerified: readNum(rawSummary, 'hashedFilesVerified'),
    scriptedReports: readNum(rawSummary, 'scriptedReports'),
    delayedLoadReports: readNum(rawSummary, 'delayedLoadReports'),
    delayedLoadLeadingQuantaExactZero: readBool(rawSummary, 'delayedLoadLeadingQuantaExactZero'),
    seededWalksChecked: readNum(rawSummary, 'seededWalksChecked'),
    seededWalkMismatches: readNum(rawSummary, 'seededWalkMismatches'),
  };

  const shadowRoot = mkdtempSync(join(tmpdir(), 'lt-parity-shadow-'));
  let staleProcessorSourceRefused: boolean;
  let staleImportedFileRefused: boolean;
  try {
    for (const entry of doc.fileHashes) {
      const dst = join(shadowRoot, entry.path);
      mkdirSync(dirname(dst), { recursive: true });
      copyFileSync(join(repoRoot, entry.path), dst);
    }

    const shadowWorklet = join(shadowRoot, 'web/src/scripts/worklet.ts');
    const origWorklet = readFileSync(shadowWorklet);
    writeFileSync(shadowWorklet, Buffer.concat([origWorklet, Buffer.from('\n// staleness probe\n', 'utf8')]));
    const staleProc = runCmd(repoRoot, binPath, [], {
      LIGHTTRACKER_PARITY_ORACLE: oraclePath,
      LIGHTTRACKER_PARITY_REPO_ROOT: shadowRoot,
      LIGHTTRACKER_PARITY_CORPUS_DIR: join(repoRoot, 'target/corpus'),
    });
    const staleProcOut = `${staleProc.stdout}\n${staleProc.stderr}`;
    staleProcessorSourceRefused =
      staleProc.status !== 0 &&
      staleProcOut.includes('web/src/scripts/worklet.ts') &&
      /sha256 mismatch/.test(staleProcOut);
    writeFileSync(shadowWorklet, origWorklet);

    const shadowImported = join(shadowRoot, 'web/src/lib/engine/protocol.ts');
    const origImported = readFileSync(shadowImported);
    writeFileSync(shadowImported, Buffer.concat([origImported, Buffer.from('\n// staleness probe\n', 'utf8')]));
    const staleImp = runCmd(repoRoot, binPath, [], {
      LIGHTTRACKER_PARITY_ORACLE: oraclePath,
      LIGHTTRACKER_PARITY_REPO_ROOT: shadowRoot,
      LIGHTTRACKER_PARITY_CORPUS_DIR: join(repoRoot, 'target/corpus'),
    });
    const staleImpOut = `${staleImp.stdout}\n${staleImp.stderr}`;
    staleImportedFileRefused =
      staleImp.status !== 0 &&
      staleImpOut.includes('web/src/lib/engine/protocol.ts') &&
      /sha256 mismatch/.test(staleImpOut);
  } finally {
    rmSync(shadowRoot, { recursive: true, force: true });
  }

  const withheldRun = runCmd(repoRoot, binPath, [], {
    LIGHTTRACKER_PARITY_ORACLE: oraclePath,
    LIGHTTRACKER_PARITY_REPO_ROOT: repoRoot,
    LIGHTTRACKER_PARITY_CORPUS_DIR: join(repoRoot, 'target/corpus'),
    LIGHTTRACKER_PARITY_TEST_WITHHOLD_ONE: '1',
  });
  const withheldReportDetected =
    withheldRun.status !== 0 && /mismatch/i.test(`${withheldRun.stdout}\n${withheldRun.stderr}`);

  return {
    corpusEntriesTested: summary.corpusEntriesTested,
    scriptedReportsMatched: summary.scriptedReports === doc.scripted.reports.length && summary.scriptedReports > 0,
    delayedLoadReportsMatched:
      summary.delayedLoadReports === doc.delayedLoad.reports.length && summary.delayedLoadReports > 0,
    delayedLoadLeadingQuantaExactZero: summary.delayedLoadLeadingQuantaExactZero,
    seededWalksChecked: summary.seededWalksChecked,
    seededWalkMismatches: summary.seededWalkMismatches,
    staleProcessorSourceRefused,
    staleImportedFileRefused,
    withheldReportDetected,
  };
}

interface RawTransportAudioProofsSummary {
  readonly songsLoadedWhilePlaying: number;
  readonly allocatedBytes: number;
  readonly deallocatedBytes: number;
  readonly retiredEngines: number;
  readonly callbacksMeasured: number;
  readonly rateRecoveryWithinOneTick: boolean;
  readonly stereoAt60FromFrameZero: boolean;
  readonly stereoChangedMidSongExact: boolean;
  readonly stereoPersistedToSecondSongExact: boolean;
  readonly stereoPreservedAcrossRateChange: boolean;
  readonly interpolationFromFrameZeroExact: boolean;
  readonly interpolationChangedMidSongExact: boolean;
  readonly interpolationPersistedToSecondSongExact: boolean;
  readonly modFilterFromFrameZeroExact: boolean;
  readonly modFilterChangedMidSongExact: boolean;
  readonly modFilterPersistedToSecondSongExact: boolean;
  readonly laterSongLoadedExact: boolean;
  readonly missingSongPlaysFirst: boolean;
  readonly playAsOpenmptExact: boolean;
}

export function runTransportAudioAndStereoProofs(
  options: TransportAudioProofsOptions,
): TransportAudioProofsResult {
  const { repoRoot } = options;
  writeCorpus(join(repoRoot, 'target/corpus'));

  const binPath = ensureStagedTestBinary(
    repoRoot,
    'lighttracker-transport',
    'transport_audio_proofs',
    'transport_audio_proofs',
    ['crates/lighttracker-engine', 'crates/lighttracker-transport'],
  );

  const run = runCmd(repoRoot, binPath, []);
  if (run.status !== 0) {
    throw new Error(`transport_audio_proofs failed (${String(run.status)}):\n${run.stdout}\n${run.stderr}`);
  }
  const rawSummary = parseJsonSummaryLine(run.stdout, 'TRANSPORT_AUDIO_PROOFS_SUMMARY=');
  const summary: RawTransportAudioProofsSummary = {
    songsLoadedWhilePlaying: readNum(rawSummary, 'songsLoadedWhilePlaying'),
    allocatedBytes: readNum(rawSummary, 'allocatedBytes'),
    deallocatedBytes: readNum(rawSummary, 'deallocatedBytes'),
    retiredEngines: readNum(rawSummary, 'retiredEngines'),
    callbacksMeasured: readNum(rawSummary, 'callbacksMeasured'),
    rateRecoveryWithinOneTick: readBool(rawSummary, 'rateRecoveryWithinOneTick'),
    stereoAt60FromFrameZero: readBool(rawSummary, 'stereoAt60FromFrameZero'),
    stereoChangedMidSongExact: readBool(rawSummary, 'stereoChangedMidSongExact'),
    stereoPersistedToSecondSongExact: readBool(rawSummary, 'stereoPersistedToSecondSongExact'),
    stereoPreservedAcrossRateChange: readBool(rawSummary, 'stereoPreservedAcrossRateChange'),
    interpolationFromFrameZeroExact: readBool(rawSummary, 'interpolationFromFrameZeroExact'),
    interpolationChangedMidSongExact: readBool(rawSummary, 'interpolationChangedMidSongExact'),
    interpolationPersistedToSecondSongExact: readBool(rawSummary, 'interpolationPersistedToSecondSongExact'),
    modFilterFromFrameZeroExact: readBool(rawSummary, 'modFilterFromFrameZeroExact'),
    modFilterChangedMidSongExact: readBool(rawSummary, 'modFilterChangedMidSongExact'),
    modFilterPersistedToSecondSongExact: readBool(rawSummary, 'modFilterPersistedToSecondSongExact'),
    laterSongLoadedExact: readBool(rawSummary, 'laterSongLoadedExact'),
    missingSongPlaysFirst: readBool(rawSummary, 'missingSongPlaysFirst'),
    playAsOpenmptExact: readBool(rawSummary, 'playAsOpenmptExact'),
  };

  const lockOrWaitCensusHits: string[] = [];
  for (const rel of [
    'crates/lighttracker-transport/src/audio_callback.rs',
    'crates/lighttracker-transport/src/protocol.rs',
  ]) {
    const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
    for (const [idx, line] of stripped.split('\n').entries()) {
      for (const pat of FORBIDDEN_LOCK_OR_WAIT_PATTERNS) {
        if (pat.regex.test(line)) {
          lockOrWaitCensusHits.push(`${rel}:${String(idx + 1)} (${pat.label})`);
        }
      }
    }
  }

  return {
    songsLoadedWhilePlaying: summary.songsLoadedWhilePlaying,
    allocatedBytes: summary.allocatedBytes,
    deallocatedBytes: summary.deallocatedBytes,
    lockOrWaitCensusHits,
    rateRecoveryWithinOneTick: summary.rateRecoveryWithinOneTick,
    stereoAt60FromFrameZero: summary.stereoAt60FromFrameZero,
    stereoChangedMidSongExact: summary.stereoChangedMidSongExact,
    stereoPersistedToSecondSongExact: summary.stereoPersistedToSecondSongExact,
    stereoPreservedAcrossRateChange: summary.stereoPreservedAcrossRateChange,
    interpolationFromFrameZeroExact: summary.interpolationFromFrameZeroExact,
    interpolationChangedMidSongExact: summary.interpolationChangedMidSongExact,
    interpolationPersistedToSecondSongExact: summary.interpolationPersistedToSecondSongExact,
    modFilterFromFrameZeroExact: summary.modFilterFromFrameZeroExact,
    modFilterChangedMidSongExact: summary.modFilterChangedMidSongExact,
    modFilterPersistedToSecondSongExact: summary.modFilterPersistedToSecondSongExact,
    laterSongLoadedExact: summary.laterSongLoadedExact,
    missingSongPlaysFirst: summary.missingSongPlaysFirst,
    playAsOpenmptExact: summary.playAsOpenmptExact,
  };
}
