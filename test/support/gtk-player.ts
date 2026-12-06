import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { inflateSync } from 'node:zlib';
import { installStaged } from './staging.ts';

const EXPECTED_DENY_ALLOW_LICENSES: readonly string[] = [
  'Apache-2.0',
  'Apache-2.0 WITH LLVM-exception',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'MIT',
  'Unicode-3.0',
  'Unicode-DFS-2016',
  'Zlib',
];

const SEND_SYNC_WRAPPER_REGEX =
  /\bunsafe\s+impl\b[^{;]*?\b(?:Send|Sync)\b|\b(?:SendWrapper|SendWeakRef|ThreadGuard|fragile)\b/g;

const SHARED_CELL_PATTERNS: readonly { readonly label: string; readonly regex: RegExp }[] = [
  { label: 'RefCell', regex: /\bRefCell\b/ },
  { label: 'UnsafeCell', regex: /\bUnsafeCell\b/ },
  { label: 'LazyCell', regex: /\bLazyCell\b/ },
  { label: 'Cell', regex: /\bCell(?:\s*<|\s*::)/ },
  { label: 'Mutex', regex: /\bMutex\b/ },
  { label: 'RwLock', regex: /\bRwLock\b/ },
  { label: 'thread_local', regex: /\bthread_local\b/ },
  { label: 'OnceCell', regex: /\bOnceCell\b/ },
  { label: 'OnceLock', regex: /\bOnceLock\b/ },
  { label: 'LazyLock', regex: /\bLazyLock\b/ },
  { label: 'static mut', regex: /\bstatic\s+mut\b/ },
];

const OS_CFG_BODY_REGEX = /\b(?:target_os|target_family|target_arch|target_env|target_vendor|unix|windows)\b/;
const STD_OS_REGEX = /\bstd\s*::\s*os\b/g;

const ALLOWED_OS_CFG_FILES = new Set([
  'crates/lighttracker-transport/src/cpal_adapter.rs',
  'crates/lighttracker-gtk/src/state_store_os.rs',
  'crates/lighttracker-gtk/src/file_dialog_os.rs',
  'crates/lighttracker-gtk/src/mpris_os.rs',
  'crates/lighttracker-gtk/src/desktop_files.rs',
  'crates/lighttracker-gtk/src/song_render.rs',
]);

const SINGLE_OWNER_AUDIO_AND_WAV_DEFINITIONS: readonly {
  readonly label: string;
  readonly regex: RegExp;
  readonly owner: string;
}[] = [
  {
    label: 'struct CallbackCore',
    regex: /\bpub\s+struct\s+CallbackCore\b/,
    owner: 'crates/lighttracker-transport/src/audio_callback.rs',
  },
  {
    label: 'trait AudioOutputPort',
    regex: /\bpub\s+trait\s+AudioOutputPort\b/,
    owner: 'crates/lighttracker-transport/src/ports.rs',
  },
  {
    label: 'trait AudioStreamHandle',
    regex: /\bpub\s+trait\s+AudioStreamHandle\b/,
    owner: 'crates/lighttracker-transport/src/ports.rs',
  },
  {
    label: 'enum AudioOpenError',
    regex: /\bpub\s+enum\s+AudioOpenError\b/,
    owner: 'crates/lighttracker-transport/src/ports.rs',
  },
  {
    label: 'struct RecordingAudioOutput',
    regex: /\bpub\s+struct\s+RecordingAudioOutput\b/,
    owner: 'crates/lighttracker-transport/src/recording.rs',
  },
  {
    label: 'struct CpalAudioOutput',
    regex: /\bpub\s+struct\s+CpalAudioOutput\b/,
    owner: 'crates/lighttracker-transport/src/cpal_adapter.rs',
  },
  {
    label: 'struct NativeTransport',
    regex: /\bpub\s+struct\s+NativeTransport\b/,
    owner: 'crates/lighttracker-transport/src/transport.rs',
  },
  {
    label: 'struct WavStreamWriter',
    regex: /\bpub\s+struct\s+WavStreamWriter\b/,
    owner: 'crates/lighttracker-wav/src/wav.rs',
  },
  {
    label: 'fn quantize',
    regex: /\bpub\s+fn\s+quantize\b/,
    owner: 'crates/lighttracker-wav/src/pcm16.rs',
  },
];

const EXPECTED_SCREENSHOTS: readonly string[] = [
  '01-empty.png',
  '02-loading.png',
  '03-cued.png',
  '04-playing.png',
  '05-paused.png',
  '06-ended.png',
  '07-failed.png',
  '08-output-absent.png',
  '09-output-lost.png',
  '10-export-at-60.png',
];

const FORMAT_TABLE_LITERAL_REGEX =
  /(?:\.(?:xm|s3m|mtm|stm|ult|far|mod|669)\b|audio\/x-(?:xm|s3m|mod|stm|far|mtm|ult|669)\b|\b(?:FastTracker|Scream Tracker|ProTracker|MultiTracker|UltraTracker|Farandole|Composer 669)\b)/i;

export interface RepoRootOptions {
  readonly repoRoot: string;
}

export interface GtkCrateCensusesResult {
  readonly gtkFeatureFlags: readonly string[];
  readonly sendSyncWrapperHits: readonly string[];
  readonly appSharedCellHits: readonly string[];
  readonly gtkSharedCellHitsCount: number;
  readonly gtkUnaccountedSharedCellHits: readonly string[];
  readonly disallowedOsCfgHits: readonly string[];
  readonly gtkFormatTableHits: readonly string[];
  readonly duplicateAudioOrWavDefinitionHits: readonly string[];
  readonly lddLibadwaitaHits: readonly string[];
  readonly readmeCoversRuntimeLibraryFamilies: boolean;
  readonly denyTomlAllowListExact: boolean;
}

export interface RunGtkWindowWalkOptions {
  readonly repoRoot: string;
  readonly screenshotDir: string;
}

export interface GtkWindowWalkResult {
  readonly stackScreensVisited: readonly string[];
  readonly allGesturesActionBacked: boolean;
  readonly playlist10kBoundRows: number;
  readonly pattern256BoundRows: number;
  readonly patternCursorMoveRebinds: number;
  readonly patternWordsMatchEngine: boolean;
  readonly delay500msParseTicks: number;
  readonly delay500msParseActionHandled: boolean;
  readonly delay500msMeasureTicks: number;
  readonly delay500msMeasureActionHandled: boolean;
  readonly delay500msBuildTicks: number;
  readonly delay500msBuildActionHandled: boolean;
  readonly unexpectedRuntimeThreads: readonly string[];
  readonly screenshotsCaptured: number;
  readonly allScreenshotsNonBlankPng: boolean;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function readBoolField(obj: Record<string, unknown>, key: string): boolean {
  const val = obj[key];
  if (typeof val !== 'boolean') {
    throw new Error(`expected boolean field '${key}' in summary JSON`);
  }
  return val;
}

function readNumberField(obj: Record<string, unknown>, key: string): number {
  const val = obj[key];
  if (typeof val !== 'number' || !Number.isFinite(val)) {
    throw new Error(`expected finite number field '${key}' in summary JSON`);
  }
  return val;
}

function readStringArrayField(obj: Record<string, unknown>, key: string): readonly string[] {
  const val = obj[key];
  if (!Array.isArray(val) || !val.every((item) => typeof item === 'string')) {
    throw new Error(`expected string[] field '${key}' in summary JSON`);
  }
  return val;
}

function parseJsonSummaryLine(stdout: string, prefix: string): Record<string, unknown> {
  for (const rawLine of stdout.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith(prefix)) continue;
    const parsed: unknown = JSON.parse(line.slice(prefix.length));
    if (!isRecord(parsed)) {
      throw new Error(`${prefix} summary value was not a JSON object`);
    }
    return parsed;
  }
  throw new Error(`missing '${prefix}' line in stdout:\n${stdout}`);
}

function runCmd(
  cwd: string,
  command: string,
  args: readonly string[],
  extraEnv: Readonly<Record<string, string>>,
): { readonly status: number; readonly stdout: string; readonly stderr: string } {
  const res = spawnSync(command, [...args], {
    cwd,
    env: { ...process.env, ...extraEnv },
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.error !== undefined) {
    throw new Error(`failed to spawn '${command} ${args.join(' ')}': ${res.error.message}`);
  }
  return {
    status: res.status ?? -1,
    stdout: res.stdout,
    stderr: res.stderr,
  };
}

function listRsFiles(repoRoot: string, relDir: string): string[] {
  const absDir = join(repoRoot, relDir);
  if (!existsSync(absDir)) return [];
  const results: string[] = [];
  for (const entry of readdirSync(absDir, { recursive: true, encoding: 'utf8' })) {
    if (!entry.endsWith('.rs')) continue;
    results.push(`${relDir}/${entry.replaceAll('\\', '/')}`);
  }
  results.sort();
  return results;
}

function newestMtimeMs(repoRoot: string, relPaths: readonly string[]): number {
  let newest = 0;
  for (const rel of relPaths) {
    const abs = join(repoRoot, rel);
    if (!existsSync(abs)) continue;
    const st = statSync(abs);
    if (st.isDirectory()) {
      for (const child of readdirSync(abs, { recursive: true, encoding: 'utf8' })) {
        const childAbs = join(abs, child);
        const childStat = statSync(childAbs);
        if (childStat.isFile() && childStat.mtimeMs > newest) newest = childStat.mtimeMs;
      }
    } else if (st.mtimeMs > newest) {
      newest = st.mtimeMs;
    }
  }
  return newest;
}

function stripRustCommentsAndStrings(src: string): string {
  const out: string[] = [];
  let i = 0;
  let blockDepth = 0;
  while (i < src.length) {
    const ch = src[i] ?? '';
    const next = src[i + 1] ?? '';
    if (blockDepth > 0) {
      if (ch === '/' && next === '*') {
        blockDepth += 1;
        out.push('  ');
        i += 2;
      } else if (ch === '*' && next === '/') {
        blockDepth -= 1;
        out.push('  ');
        i += 2;
      } else {
        out.push(ch === '\n' ? '\n' : ' ');
        i += 1;
      }
      continue;
    }
    if (ch === '/' && next === '/') {
      while (i < src.length && src[i] !== '\n') {
        out.push(' ');
        i += 1;
      }
      continue;
    }
    if (ch === '/' && next === '*') {
      blockDepth = 1;
      out.push('  ');
      i += 2;
      continue;
    }
    if ((ch === 'r' || ch === 'b') && (next === '"' || next === '#' || (ch === 'b' && next === 'r'))) {
      let j = i + 1;
      if (ch === 'b' && next === 'r') j += 1;
      let hashes = 0;
      while (src[j] === '#') {
        hashes += 1;
        j += 1;
      }
      if (src[j] === '"') {
        out.push(' '.repeat(j - i + 1));
        i = j + 1;
        while (i < src.length) {
          if (src[i] === '"') {
            let matchHashes = 0;
            while (matchHashes < hashes && src[i + 1 + matchHashes] === '#') matchHashes += 1;
            if (matchHashes === hashes) {
              out.push(' '.repeat(1 + hashes));
              i += 1 + hashes;
              break;
            }
          }
          out.push(src[i] === '\n' ? '\n' : ' ');
          i += 1;
        }
        continue;
      }
    }
    if (ch === '"') {
      out.push(' ');
      i += 1;
      while (i < src.length) {
        const cur = src[i] ?? '';
        if (cur === '\\') {
          out.push(' ');
          i += 1;
          if (i < src.length) {
            out.push(src[i] === '\n' ? '\n' : ' ');
            i += 1;
          }
          continue;
        }
        out.push(cur === '\n' ? '\n' : ' ');
        i += 1;
        if (cur === '"') break;
      }
      continue;
    }
    if (ch === "'" && (next === '\\' || src[i + 2] === "'")) {
      out.push(' ');
      i += 1;
      if (next === '\\') {
        out.push(' ');
        i += 1;
        while (i < src.length && src[i] !== "'" && src[i] !== '\n') {
          out.push(' ');
          i += 1;
        }
        if (src[i] === "'") {
          out.push(' ');
          i += 1;
        }
      } else {
        out.push('  ');
        i += 2;
      }
      continue;
    }
    out.push(ch);
    i += 1;
  }
  return out.join('');
}

function lineNumberAt(text: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i += 1) {
    if (text[i] === '\n') line += 1;
  }
  return line;
}

function findDisallowedOsCfgLines(stripped: string): number[] {
  const lines = new Set<number>();
  for (const match of stripped.matchAll(STD_OS_REGEX)) {
    lines.add(lineNumberAt(stripped, match.index));
  }
  const cfgRe = /\bcfg(?:_attr)?\s*!?\s*\(/g;
  for (const match of stripped.matchAll(cfgRe)) {
    const startIdx = match.index;
    const openIdx = startIdx + match[0].length - 1;
    let depth = 1;
    let pos = openIdx + 1;
    while (pos < stripped.length && depth > 0) {
      const ch = stripped[pos];
      if (ch === '(') depth += 1;
      else if (ch === ')') depth -= 1;
      pos += 1;
    }
    const body = stripped.slice(openIdx + 1, Math.max(openIdx + 1, pos - 1));
    if (OS_CFG_BODY_REGEX.test(body)) {
      lines.add(lineNumberAt(stripped, startIdx));
    }
  }
  return [...lines].sort((a, b) => a - b);
}

function stripCfgTestTail(src: string): string {
  const codeOnly = stripRustCommentsAndStrings(src);
  const idx = codeOnly.search(/#\[\s*cfg\s*\(\s*test\s*\)\s*\]/);
  return idx >= 0 ? src.slice(0, idx) : src;
}

function extractRustStringLiterals(src: string): readonly { readonly line: number; readonly value: string }[] {
  const literals: { readonly line: number; readonly value: string }[] = [];
  let i = 0;
  let line = 1;
  let blockDepth = 0;
  while (i < src.length) {
    const ch = src[i] ?? '';
    const next = src[i + 1] ?? '';
    if (blockDepth > 0) {
      if (ch === '/' && next === '*') {
        blockDepth += 1;
        i += 2;
      } else if (ch === '*' && next === '/') {
        blockDepth -= 1;
        i += 2;
      } else {
        if (ch === '\n') line += 1;
        i += 1;
      }
      continue;
    }
    if (ch === '/' && next === '/') {
      while (i < src.length && src[i] !== '\n') i += 1;
      continue;
    }
    if (ch === '/' && next === '*') {
      blockDepth = 1;
      i += 2;
      continue;
    }
    if (ch === "'" && (next === '\\' || src[i + 2] === "'")) {
      i += 1;
      if (next === '\\') {
        i += 1;
        while (i < src.length && src[i] !== "'" && src[i] !== '\n') i += 1;
        if (src[i] === "'") i += 1;
      } else {
        i += 2;
      }
      continue;
    }
    if ((ch === 'r' && (next === '"' || next === '#')) || (ch === 'b' && next === 'r')) {
      let j = ch === 'b' ? i + 2 : i + 1;
      let hashes = 0;
      while (src[j] === '#') {
        hashes += 1;
        j += 1;
      }
      if (src[j] === '"') {
        const startLine = line;
        i = j + 1;
        let val = '';
        while (i < src.length) {
          if (src[i] === '"') {
            let matchHashes = 0;
            while (matchHashes < hashes && src[i + 1 + matchHashes] === '#') matchHashes += 1;
            if (matchHashes === hashes) {
              i += 1 + hashes;
              break;
            }
          }
          const cur = src[i] ?? '';
          if (cur === '\n') line += 1;
          val += cur;
          i += 1;
        }
        literals.push({ line: startLine, value: val });
        continue;
      }
    }
    if (ch === '"') {
      const startLine = line;
      i += 1;
      let val = '';
      while (i < src.length) {
        const cur = src[i] ?? '';
        if (cur === '\\') {
          val += src[i + 1] ?? '';
          if (src[i + 1] === '\n') line += 1;
          i += 2;
          continue;
        }
        if (cur === '"') {
          i += 1;
          break;
        }
        if (cur === '\n') line += 1;
        val += cur;
        i += 1;
      }
      literals.push({ line: startLine, value: val });
      continue;
    }
    if (ch === '\n') line += 1;
    i += 1;
  }
  return literals;
}

function ensureStagedBin(
  repoRoot: string,
  kind: 'bin' | 'test',
  pkg: string,
  targetName: string,
  stagedName: string,
  watchDirs: readonly string[],
): string {
  const staged = join(repoRoot, 'target/verify-bins', stagedName);
  const srcNewest = newestMtimeMs(repoRoot, [...watchDirs, 'Cargo.toml', 'Cargo.lock']);
  if (existsSync(staged) && statSync(staged).mtimeMs >= srcNewest) {
    return staged;
  }
  const args =
    kind === 'bin'
      ? ['build', '--locked', '--profile', 'program', '-p', pkg, '--bin', targetName, '--message-format=json']
      : ['test', '--locked', '--profile', 'program', '-p', pkg, '--test', targetName, '--no-run', '--message-format=json'];
  const build = runCmd(repoRoot, 'cargo', args, {});
  if (build.status !== 0) {
    throw new Error(`cargo ${args.join(' ')} failed (${String(build.status)}):\n${build.stdout}\n${build.stderr}`);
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
      parsed['target']['name'] === targetName &&
      typeof parsed['executable'] === 'string'
    ) {
      executable = parsed['executable'];
    }
  }
  if (executable === undefined || !existsSync(executable)) {
    throw new Error(`could not locate built executable for ${pkg}/${targetName}`);
  }
  mkdirSync(join(repoRoot, 'target/verify-bins'), { recursive: true });
  installStaged(executable, staged);
  return staged;
}

function parseGtkFeatureFlags(cargoToml: string): readonly string[] {
  const match = /^\s*gtk4\s*=\s*\{[^}\n]*features\s*=\s*\[([^\]]*)\]/m.exec(cargoToml);
  if (match === null) return [];
  const raw = match[1] ?? '';
  const flags: string[] = [];
  for (const item of raw.matchAll(/"([^"]+)"/g)) {
    const flag = item[1];
    if (flag !== undefined) flags.push(flag);
  }
  return flags;
}

function parseDenyAllowList(denyToml: string): readonly string[] {
  const sectionMatch = /\[licenses\]([\s\S]*?)(?:\n\[|$)/.exec(denyToml);
  if (sectionMatch === null) return [];
  const allowMatch = /allow\s*=\s*\[([\s\S]*?)\]/.exec(sectionMatch[1] ?? '');
  if (allowMatch === null) return [];
  const values: string[] = [];
  for (const item of (allowMatch[1] ?? '').matchAll(/"([^"]+)"/g)) {
    const spdx = item[1];
    if (spdx !== undefined) values.push(spdx);
  }
  return [...values].sort();
}

function paethPredictor(a: number, b: number, c: number): number {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  if (pa <= pb && pa <= pc) return a;
  if (pb <= pc) return b;
  return c;
}

function verifyPngNonBlankWithPixelVariance(pngPath: string): boolean {
  if (!existsSync(pngPath)) return false;
  const buf = readFileSync(pngPath);
  if (buf.length < 1024) return false;
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  if (!buf.subarray(0, 8).equals(sig)) return false;

  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = 0;
  let interlace = -1;
  const idatChunks: Buffer[] = [];
  let offset = 8;
  while (offset + 8 <= buf.length) {
    const length = buf.readUInt32BE(offset);
    const kind = buf.subarray(offset + 4, offset + 8).toString('ascii');
    const dataStart = offset + 8;
    const dataEnd = dataStart + length;
    if (dataEnd + 4 > buf.length) return false;
    if (kind === 'IHDR' && length >= 13) {
      width = buf.readUInt32BE(dataStart);
      height = buf.readUInt32BE(dataStart + 4);
      bitDepth = buf.readUInt8(dataStart + 8);
      colorType = buf.readUInt8(dataStart + 9);
      interlace = buf.readUInt8(dataStart + 12);
    } else if (kind === 'IDAT') {
      idatChunks.push(buf.subarray(dataStart, dataEnd));
    } else if (kind === 'IEND') {
      break;
    }
    offset = dataEnd + 4;
  }
  if (
    width < 640 ||
    height < 480 ||
    bitDepth !== 8 ||
    interlace !== 0 ||
    (colorType !== 2 && colorType !== 6) ||
    idatChunks.length === 0
  ) {
    return false;
  }

  const raw = inflateSync(Buffer.concat(idatChunks));
  const bpp = colorType === 6 ? 4 : 3;
  const rowBytes = width * bpp;
  const stride = 1 + rowBytes;
  if (raw.length < stride * height) return false;

  let prevRow = new Uint8Array(rowBytes);
  let curRow = new Uint8Array(rowBytes);
  const distinct = new Set<number>();
  const rowStep = Math.max(1, Math.floor(height / 40));
  const colStep = Math.max(1, Math.floor(width / 40));

  for (let y = 0; y < height; y += 1) {
    const rowStart = y * stride;
    const filter = raw[rowStart] ?? 255;
    for (let i = 0; i < rowBytes; i += 1) {
      const rawByte = raw[rowStart + 1 + i] ?? 0;
      const left = i >= bpp ? (curRow[i - bpp] ?? 0) : 0;
      const up = prevRow[i] ?? 0;
      const upLeft = i >= bpp ? (prevRow[i - bpp] ?? 0) : 0;
      let recon: number;
      if (filter === 0) {
        recon = rawByte;
      } else if (filter === 1) {
        recon = (rawByte + left) & 0xff;
      } else if (filter === 2) {
        recon = (rawByte + up) & 0xff;
      } else if (filter === 3) {
        recon = (rawByte + ((left + up) >> 1)) & 0xff;
      } else if (filter === 4) {
        recon = (rawByte + paethPredictor(left, up, upLeft)) & 0xff;
      } else {
        return false;
      }
      curRow[i] = recon;
    }

    if (y % rowStep === 0) {
      for (let x = 0; x < width; x += colStep) {
        const px = x * bpp;
        if (colorType === 6 && (curRow[px + 3] ?? 0) === 0) continue;
        const r = curRow[px] ?? 0;
        const g = curRow[px + 1] ?? 0;
        const b = curRow[px + 2] ?? 0;
        distinct.add((r << 16) | (g << 8) | b);
        if (distinct.size >= 16) return true;
      }
    }

    const swap = prevRow;
    prevRow = curRow;
    curRow = swap;
  }
  return distinct.size >= 16;
}

function executeWindowWalk(repoRoot: string, screenshotDir: string): GtkWindowWalkResult {
  const walkBin = ensureStagedBin(
    repoRoot,
    'test',
    'lighttracker-gtk',
    'gtk_window_walk',
    'gtk_window_walk',
    [
      'crates/lighttracker-engine',
      'crates/lighttracker-wav',
      'crates/lighttracker-transport',
      'crates/lighttracker-app',
      'crates/lighttracker-gtk',
      'data',
    ],
  );
  mkdirSync(screenshotDir, { recursive: true });
  const script = [
    'set -eu',
    'LOG_DIR="$(mktemp -d /tmp/lt-gtk-test.XXXXXX)"',
    'DISPLAY_NUM=91',
    'while [ -e "/tmp/.X${DISPLAY_NUM}-lock" ]; do DISPLAY_NUM=$((DISPLAY_NUM + 1)); done',
    'Xvfb ":${DISPLAY_NUM}" -screen 0 1280x960x24 -nolisten tcp >"${LOG_DIR}/xvfb.log" 2>&1 &',
    'XVFB_PID=$!',
    'trap \'kill "$XVFB_PID" 2>/dev/null || :; rm -rf "$LOG_DIR"\' EXIT',
    'sleep 1',
    'DISPLAY=":${DISPLAY_NUM}" GDK_BACKEND=x11 GSK_RENDERER=cairo GTK_A11Y=atspi dbus-run-session -- bash -ceu \'',
    '  LAUNCHER=/usr/libexec/at-spi-bus-launcher',
    '  [ -x "$LAUNCHER" ] || LAUNCHER=/usr/lib/at-spi2-core/at-spi-bus-launcher',
    '  "$LAUNCHER" --launch-immediately >"$3/atspi.log" 2>&1 &',
    '  ATSPI_PID=$!',
    '  trap "kill $ATSPI_PID 2>/dev/null || :; wait $ATSPI_PID 2>/dev/null || :" EXIT',
    '  sleep 1',
    '  LIGHTTRACKER_GTK_SCREENSHOT_DIR="$1" "$2"',
    '\' _ "$1" "$2" "$LOG_DIR"',
  ].join('\n');
  const res = runCmd(repoRoot, 'bash', ['-ceu', script, '_', screenshotDir, walkBin], {});
  if (res.status !== 0) {
    throw new Error(`gtk_window_walk failed (${String(res.status)}):\n${res.stdout}\n${res.stderr}`);
  }
  const obj = parseJsonSummaryLine(res.stdout, 'GTK_WINDOW_WALK_SUMMARY=');

  let diskPngsValid = 0;
  for (const name of EXPECTED_SCREENSHOTS) {
    if (verifyPngNonBlankWithPixelVariance(join(screenshotDir, name))) {
      diskPngsValid += 1;
    }
  }
  const screenshotsCaptured = Math.min(readNumberField(obj, 'screenshotsCaptured'), diskPngsValid);
  const allScreenshotsNonBlankPng =
    readBoolField(obj, 'allScreenshotsNonBlankPng') && diskPngsValid === EXPECTED_SCREENSHOTS.length;

  return {
    stackScreensVisited: readStringArrayField(obj, 'stackScreensVisited'),
    allGesturesActionBacked: readBoolField(obj, 'allGesturesActionBacked'),
    playlist10kBoundRows: readNumberField(obj, 'playlist10kBoundRows'),
    pattern256BoundRows: readNumberField(obj, 'pattern256BoundRows'),
    patternCursorMoveRebinds: readNumberField(obj, 'patternCursorMoveRebinds'),
    patternWordsMatchEngine: readBoolField(obj, 'patternWordsMatchEngine'),
    delay500msParseTicks: readNumberField(obj, 'delay500msParseTicks'),
    delay500msParseActionHandled: readBoolField(obj, 'delay500msParseActionHandled'),
    delay500msMeasureTicks: readNumberField(obj, 'delay500msMeasureTicks'),
    delay500msMeasureActionHandled: readBoolField(obj, 'delay500msMeasureActionHandled'),
    delay500msBuildTicks: readNumberField(obj, 'delay500msBuildTicks'),
    delay500msBuildActionHandled: readBoolField(obj, 'delay500msBuildActionHandled'),
    unexpectedRuntimeThreads: readStringArrayField(obj, 'unexpectedRuntimeThreads'),
    screenshotsCaptured,
    allScreenshotsNonBlankPng,
  };
}

export function verifyGtkCrateCensusesAndLinkage(options: RepoRootOptions): GtkCrateCensusesResult {
  const { repoRoot } = options;

  const gtkCargoToml = readFileSync(join(repoRoot, 'crates/lighttracker-gtk/Cargo.toml'), 'utf8');
  const gtkFeatureFlags = parseGtkFeatureFlags(gtkCargoToml);

  const sendSyncWrapperHits: string[] = [];
  for (const crateEntry of readdirSync(join(repoRoot, 'crates'), { withFileTypes: true })) {
    if (!crateEntry.isDirectory()) continue;
    for (const rel of listRsFiles(repoRoot, `crates/${crateEntry.name}`)) {
      const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
      for (const match of stripped.matchAll(SEND_SYNC_WRAPPER_REGEX)) {
        sendSyncWrapperHits.push(`${rel}:${String(lineNumberAt(stripped, match.index))}`);
      }
    }
  }

  const appSharedCellHits: string[] = [];
  for (const rel of listRsFiles(repoRoot, 'crates/lighttracker-app/src')) {
    const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
    for (const [idx, line] of stripped.split('\n').entries()) {
      for (const pat of SHARED_CELL_PATTERNS) {
        if (pat.regex.test(line)) {
          appSharedCellHits.push(`${rel}:${String(idx + 1)} (${pat.label})`);
        }
      }
    }
  }

  const allowedGtkAdapterCells = new Set(['RefCell', 'Cell', 'Mutex']);
  let gtkSharedCellHitsCount = 0;
  const gtkUnaccountedSharedCellHits: string[] = [];
  for (const rel of listRsFiles(repoRoot, 'crates/lighttracker-gtk/src')) {
    const isOsOrIoAdapter = rel.endsWith('_os.rs') || rel === 'crates/lighttracker-gtk/src/io_worker.rs';
    const rawStripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
    const stripped = isOsOrIoAdapter
      ? rawStripped.replace(/(?<=^|[\s;{}])use\s+[^;]*;/g, (match) => match.replace(/[^\n]/g, ' '))
      : rawStripped;
    for (const [idx, line] of stripped.split('\n').entries()) {
      for (const pat of SHARED_CELL_PATTERNS) {
        if (!pat.regex.test(line)) continue;
        if (isOsOrIoAdapter && allowedGtkAdapterCells.has(pat.label)) {
          const isConstructorOrRefParam =
            new RegExp(`\\b${pat.label}\\s*::`).test(line) ||
            new RegExp(`&(?:\\s*'[A-Za-z0-9_]+\\s+)?(?:mut\\s+)?${pat.label}\\b`).test(line);
          if (!isConstructorOrRefParam) {
            gtkSharedCellHitsCount += 1;
          }
        } else {
          gtkSharedCellHitsCount += 1;
          gtkUnaccountedSharedCellHits.push(`${rel}:${String(idx + 1)} (${pat.label})`);
        }
      }
    }
  }

  const disallowedOsCfgHits: string[] = [];
  for (const crateDir of ['crates/lighttracker-transport', 'crates/lighttracker-app', 'crates/lighttracker-gtk']) {
    for (const rel of listRsFiles(repoRoot, crateDir)) {
      if (ALLOWED_OS_CFG_FILES.has(rel)) continue;
      const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
      for (const lineNum of findDisallowedOsCfgLines(stripped)) {
        disallowedOsCfgHits.push(`${rel}:${String(lineNum)}`);
      }
    }
  }

  const gtkFormatTableHits: string[] = [];
  for (const rel of listRsFiles(repoRoot, 'crates/lighttracker-gtk/src')) {
    const raw = stripCfgTestTail(readFileSync(join(repoRoot, rel), 'utf8'));
    for (const lit of extractRustStringLiterals(raw)) {
      if (FORMAT_TABLE_LITERAL_REGEX.test(lit.value.trim())) {
        gtkFormatTableHits.push(`${rel}:${String(lit.line)} (${lit.value})`);
      }
    }
  }

  const allCrateSrcFiles: string[] = [];
  for (const crateEntry of readdirSync(join(repoRoot, 'crates'), { withFileTypes: true })) {
    if (!crateEntry.isDirectory()) continue;
    allCrateSrcFiles.push(...listRsFiles(repoRoot, `crates/${crateEntry.name}/src`));
  }
  const duplicateAudioOrWavDefinitionHits: string[] = [];
  for (const def of SINGLE_OWNER_AUDIO_AND_WAV_DEFINITIONS) {
    const owners: string[] = [];
    for (const rel of allCrateSrcFiles) {
      const stripped = stripRustCommentsAndStrings(readFileSync(join(repoRoot, rel), 'utf8'));
      if (def.regex.test(stripped)) owners.push(rel);
    }
    if (owners.length !== 1 || owners[0] !== def.owner) {
      duplicateAudioOrWavDefinitionHits.push(`${def.label}: [${owners.join(', ')}]`);
    }
  }

  const gtkBin = ensureStagedBin(
    repoRoot,
    'bin',
    'lighttracker-gtk',
    'lighttracker-gtk',
    'lighttracker-gtk',
    [
      'crates/lighttracker-engine',
      'crates/lighttracker-wav',
      'crates/lighttracker-transport',
      'crates/lighttracker-app',
      'crates/lighttracker-gtk',
      'data',
    ],
  );
  const ldd = runCmd(repoRoot, 'ldd', [gtkBin], {});
  if (ldd.status !== 0) {
    throw new Error(`ldd ${gtkBin} failed (${String(ldd.status)}): ${ldd.stderr}`);
  }
  const lddLines = ldd.stdout
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
  const lddLibadwaitaHits = lddLines.filter((l) => /adwaita/i.test(l));
  const lddLibdbusHits = lddLines.filter((l) => /libdbus-1/i.test(l));
  const lddConcreteLibs = lddLines
    .map((line) => {
      const firstToken = line.split(/\s+/)[0] ?? '';
      return firstToken.split('/').pop() ?? '';
    })
    .filter((lib) => lib.length > 0 && lib !== 'linux-vdso.so.1' && !lib.startsWith('ld-linux'));

  const readme = readFileSync(join(repoRoot, 'README.md'), 'utf8');
  const desktopSectionMatch = /## Desktop player([\s\S]*?)(?:\n## |$)/.exec(readme);
  const desktopSection = desktopSectionMatch?.[1] ?? '';
  const requiredLicenseTokens = [
    'LGPL-2.1+',
    'MPL-1.1',
    'GPL-2+',
    'GPL-3.0-with-GCC-exception',
    'libadwaita',
    'libdbus-1',
  ];
  const readmeCoversRuntimeLibraryFamilies =
    desktopSection.length > 0 &&
    lddLibdbusHits.length === 0 &&
    lddConcreteLibs.length > 0 &&
    lddConcreteLibs.every((lib) => desktopSection.includes(lib)) &&
    requiredLicenseTokens.every((tok) => desktopSection.includes(tok));

  const denyToml = readFileSync(join(repoRoot, 'deny.toml'), 'utf8');
  const actualAllow = parseDenyAllowList(denyToml);
  const denyTomlAllowListExact =
    actualAllow.length === EXPECTED_DENY_ALLOW_LICENSES.length &&
    actualAllow.every((spdx, idx) => spdx === EXPECTED_DENY_ALLOW_LICENSES[idx]);

  return {
    gtkFeatureFlags,
    sendSyncWrapperHits,
    appSharedCellHits,
    gtkSharedCellHitsCount,
    gtkUnaccountedSharedCellHits,
    disallowedOsCfgHits,
    gtkFormatTableHits,
    duplicateAudioOrWavDefinitionHits,
    lddLibadwaitaHits,
    readmeCoversRuntimeLibraryFamilies,
    denyTomlAllowListExact,
  };
}

export function runGtkWindowWalkVirtualizationAndDelays(options: RunGtkWindowWalkOptions): GtkWindowWalkResult {
  return executeWindowWalk(options.repoRoot, options.screenshotDir);
}
