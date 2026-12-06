import { spawnSync, type SpawnSyncReturns } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';
import { DEFAULT_MOD_FILTER, type ModFilter } from '../../web/src/lib/engine/protocol.ts';
import { EXPORT_BLOCK_FRAMES } from '../../web/src/lib/export/render.ts';
import { FILE_TYPES, FORMAT_NAMES, READ_FORMATS } from '../../web/src/lib/formats.ts';
import { CORPUS, ensureFixturesMaterialized, writeCorpus } from './corpus.ts';
import { getShippedHost } from './wasm-host.ts';

const C_NATIVE_STATIC_LIBS = ['-lgcc_s', '-lutil', '-lrt', '-lpthread', '-lm', '-ldl', '-lc'] as const;
const ALLOWED_STANDIN_STD_HEADERS = new Set([
  'errno.h',
  'stddef.h',
  'stdint.h',
  'stdio.h',
  'stdlib.h',
  'string.h',
]);

export interface CLibraryOptions {
  readonly repoRoot: string;
}

export interface HeaderFormatRow {
  readonly shortName: string;
  readonly trackerName: string;
  readonly extension: string;
  readonly mediaTypes: readonly string[];
}

export interface HeaderSymbolsAndAbiPinResult {
  readonly regenerationDiffBytes: number;
  readonly c99SyntaxOk: boolean;
  readonly cpp17SyntaxOk: boolean;
  readonly doubleIncludeC99Ok: boolean;
  readonly doubleIncludeCpp17Ok: boolean;
  readonly missingCppGuardSyntaxOk: boolean;
  readonly missingCppGuardLinkFailed: boolean;
  readonly declaredFunctionCount: number;
  readonly sharedSymbolCount: number;
  readonly sharedExactMatch: boolean;
  readonly faultSharedExactMatch: boolean;
  readonly staticContainsAllDeclared: boolean;
  readonly committedAbiPinMatches: boolean;
  readonly abiPinDetectsWidenParam: boolean;
  readonly abiPinDetectsRemoveFn: boolean;
  readonly abiPinDetectsCodeChange: boolean;
  readonly abiPinDetectsFormatReorder: boolean;
  readonly abiPinIgnoresCommentReword: boolean;
  readonly abiPinIgnoresDeclSwap: boolean;
}

export interface StandinAndCppParityResult {
  readonly standinIncludesClean: boolean;
  readonly unexpectedStandinIncludes: readonly string[];
  readonly shippedFlagsHaveLto: boolean;
  readonly shippedFlagsHaveOverflowChecks: boolean;
  readonly shippedFlagsAvoidPanicAbort: boolean;
  readonly formatsOutputMatchesStaticAndShared: boolean;
  readonly probeAndInfoVerified: boolean;
  readonly controlsSeekAndPositionVerified: boolean;
  readonly stereoSeparationMatchesCliWav: boolean;
  readonly corpusCheckedCount: number;
  readonly f32StaticSharedMismatchCount: number;
  readonly f32EngineMismatchCount: number;
  readonly i16StaticSharedMismatchCount: number;
  readonly i16CliWavMismatchCount: number;
  readonly cppSmokeStaticPassed: boolean;
  readonly cppSmokeSharedPassed: boolean;
  readonly cppSmokeCallsAllDeclaredFunctions: boolean;
}

export interface CHarnessGuardsThreadsFaultResult {
  readonly guardedStaticPassed: boolean;
  readonly guardedSharedPassed: boolean;
  readonly guardedFilesVerified: number;
  readonly overflowF32Signal: string | null;
  readonly overflowI16Signal: string | null;
  readonly threadsStaticPassed: boolean;
  readonly threadsSharedPassed: boolean;
  readonly faultHarnessPassed: boolean;
  readonly faultPrintedPanicToStderr: boolean;
}

export interface ReadmeAndGateToolResult {
  readonly callsAndLimitsPrecedingBuild: boolean;
  readonly readmeCommandsExecuted: number;
  readonly readmeCommandFailures: readonly string[];
  readonly readmeRegeneratedHeaderIdentical: boolean;
  readonly excludedLibsPluginExports: readonly string[];
  readonly excludedLibsLeakedLtSymbols: readonly string[];
  readonly gateMissingCbindgenExitCode: number | null;
  readonly gateMissingCbindgenNamedTool: boolean;
}

function withTempDir<T>(prefix: string, body: (dir: string) => T): T {
  const dir = mkdtempSync(join(tmpdir(), `lt-clib-${prefix}-`));
  try {
    return body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function hasCachedCargoRegistry(repoRoot: string): boolean {
  const envCargoHome = process.env['CARGO_HOME'];
  const cargoHome =
    envCargoHome !== undefined && envCargoHome.length > 0
      ? resolve(repoRoot, envCargoHome)
      : join(homedir(), '.cargo');
  return existsSync(join(cargoHome, 'registry/cache')) && existsSync(join(cargoHome, 'registry/index'));
}

function runUtf8(
  command: string,
  args: readonly string[],
  options: { readonly cwd: string; readonly env?: NodeJS.ProcessEnv },
): SpawnSyncReturns<string> {
  const res = spawnSync(command, [...args], {
    cwd: options.cwd,
    env: options.env ?? process.env,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.error !== undefined) {
    throw new Error(`failed to launch '${command} ${args.join(' ')}': ${res.error.message}`);
  }
  return res;
}

function runBytes(
  command: string,
  args: readonly string[],
  options: { readonly cwd: string },
): SpawnSyncReturns<Buffer> {
  const res = spawnSync(command, [...args], {
    cwd: options.cwd,
    encoding: 'buffer',
    maxBuffer: 128 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.error !== undefined) {
    throw new Error(`failed to launch '${command} ${args.join(' ')}': ${res.error.message}`);
  }
  return res;
}

function requireStagedArtifact(repoRoot: string, name: string): string {
  const abs = join(repoRoot, 'target/verify-bins', name);
  if (!existsSync(abs)) {
    throw new Error(`missing staged artifact '${abs}'; run 'npm run rust:gate' first`);
  }
  return abs;
}

function stripCComments(source: string): string {
  let out = '';
  let i = 0;
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (ch === '/' && next === '*') {
      out += ' ';
      i += 2;
      while (i < source.length) {
        if (source[i] === '*' && source[i + 1] === '/') {
          i += 2;
          break;
        }
        if (source[i] === '\n') {
          out += '\n';
        }
        i += 1;
      }
      continue;
    }
    if (ch === '/' && next === '/') {
      i += 2;
      while (i < source.length && source[i] !== '\n') {
        i += 1;
      }
      continue;
    }
    out += ch ?? '';
    i += 1;
  }
  return out;
}

function collapseWhitespace(text: string): string {
  return text.trim().replace(/\s+/g, ' ');
}

function normalizeCDecl(raw: string): string {
  const collapsed = collapseWhitespace(raw);
  let out = '';
  for (let i = 0; i < collapsed.length; i++) {
    const ch = collapsed[i];
    if (ch === '(') {
      if (out.endsWith(' ')) out = out.slice(0, -1);
      out += '(';
      if (collapsed[i + 1] === ' ') i += 1;
    } else if (ch === ')') {
      if (out.endsWith(' ')) out = out.slice(0, -1);
      out += ')';
    } else if (ch === ',') {
      if (out.endsWith(' ')) out = out.slice(0, -1);
      out += ', ';
      if (collapsed[i + 1] === ' ') i += 1;
    } else if (ch === '*') {
      const prev = out.at(-1);
      if (prev !== undefined && prev !== ' ' && prev !== '(' && prev !== '*') {
        out += ' ';
      }
      out += '*';
      if (collapsed[i + 1] === ' ') i += 1;
    } else if (ch !== undefined) {
      out += ch;
    }
  }
  return out.trim();
}

function asciiSort(items: readonly string[]): readonly string[] {
  return [...items].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

export function canonicalizeCLibraryAbi(options: {
  readonly headerText: string;
  readonly formats: readonly HeaderFormatRow[];
}): { readonly version: number; readonly pinText: string; readonly declaredFunctions: readonly string[] } {
  const stripped = stripCComments(options.headerText.replaceAll('\r\n', '\n'));
  const macros: string[] = [];
  let version: number | undefined;
  const nonPreproc: string[] = [];

  for (const rawLine of stripped.split('\n')) {
    const trimmed = rawLine.trim();
    if (trimmed.startsWith('#')) {
      const m = /^#\s*define\s+(LT_[A-Z0-9_]+)\s+(.+)$/.exec(trimmed);
      if (m?.[1] !== undefined && m[2] !== undefined && m[1] !== 'LT_LIGHTTRACKER_H') {
        const name = m[1];
        const val = collapseWhitespace(m[2]);
        if (name === 'LT_INTERFACE_VERSION') {
          version = Number(val);
        }
        macros.push(`#define ${name} ${val}`);
      }
      continue;
    }
    nonPreproc.push(rawLine);
  }

  if (version === undefined || !Number.isInteger(version)) {
    throw new Error('missing valid #define LT_INTERFACE_VERSION in header');
  }

  const body = nonPreproc
    .join('\n')
    .replace(/\bextern\s+"C"\s*\{/g, ' ')
    .replaceAll('}', ' ');

  const decls: string[] = [];
  const declaredFns: string[] = [];
  for (const rawStmt of body.split(';')) {
    const norm = normalizeCDecl(rawStmt);
    if (norm.length === 0) continue;
    if (norm.startsWith('typedef ') || norm.includes('lt_')) {
      decls.push(`${norm};`);
      const fnMatch = /\b(lt_[a-z0-9_]+)\s*\(/.exec(norm);
      if (fnMatch?.[1] !== undefined) {
        declaredFns.push(fnMatch[1]);
      }
    }
  }

  const lines: string[] = [
    `interface_version=${String(version)}`,
    ...asciiSort(macros),
    ...asciiSort(decls),
    ...options.formats.map((f, idx) => {
      const ext = f.extension.startsWith('.') ? f.extension.slice(1) : f.extension;
      return `format[${String(idx)}]=${f.shortName}|${f.trackerName}|${ext}|${f.mediaTypes.join(',')}`;
    }),
  ];

  return {
    version,
    pinText: `${lines.join('\n')}\n`,
    declaredFunctions: asciiSort(declaredFns),
  };
}

function defaultFormatRows(): readonly HeaderFormatRow[] {
  return READ_FORMATS.map((fmt) => ({
    shortName: fmt,
    trackerName: FORMAT_NAMES[fmt],
    extension: FILE_TYPES[fmt].extension,
    mediaTypes: FILE_TYPES[fmt].mediaTypes,
  }));
}

function parseNmDefinedDynamicSymbols(nmStdout: string): readonly string[] {
  const syms: string[] = [];
  for (const rawLine of nmStdout.replaceAll('\r\n', '\n').split('\n')) {
    const line = rawLine.trim();
    if (line.length === 0) continue;
    const parts = line.split(/\s+/);
    const name = parts.at(-1);
    if (name !== undefined && name.length > 0) {
      syms.push(name);
    }
  }
  return asciiSort([...new Set(syms)]);
}

function parseNmDefinedStaticTextSymbols(nmStdout: string): ReadonlySet<string> {
  const syms = new Set<string>();
  for (const rawLine of nmStdout.replaceAll('\r\n', '\n').split('\n')) {
    const line = rawLine.trim();
    if (line.length === 0 || line.endsWith(':')) continue;
    const parts = line.split(/\s+/);
    if (parts.length >= 3 && parts[1] === 'T' && parts[2] !== undefined) {
      syms.add(parts[2]);
    }
  }
  return syms;
}

function arraysEqual(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

export function verifyHeaderSymbolsAndAbiPin(options: CLibraryOptions): HeaderSymbolsAndAbiPinResult {
  const { repoRoot } = options;
  const headerPath = join(repoRoot, 'crates/lighttracker-c/include/lighttracker.h');
  const cbindgenTomlPath = join(repoRoot, 'crates/lighttracker-c/cbindgen.toml');
  const abiPinPath = join(repoRoot, 'crates/lighttracker-c/abi-pin.txt');
  const stagedShared = requireStagedArtifact(repoRoot, 'liblighttracker_c.so');
  const stagedFaultShared = requireStagedArtifact(repoRoot, 'liblighttracker_c_fault.so');
  const stagedStatic = requireStagedArtifact(repoRoot, 'liblighttracker_c.a');

  const committedHeader = readFileSync(headerPath, 'utf8');
  const committedAbiPin = readFileSync(abiPinPath, 'utf8').replaceAll('\r\n', '\n');

  return withTempDir('header-abi', (dir) => {
    const regenDir = join(dir, 'regen');
    mkdirSync(regenDir, { recursive: true });
    const regenPath = join(regenDir, 'lighttracker.h');
    const regen = runUtf8(
      'cbindgen',
      ['--config', cbindgenTomlPath, '--crate', 'lighttracker-c', '--output', regenPath],
      { cwd: repoRoot },
    );
    if (regen.status !== 0) {
      throw new Error(`cbindgen failed (${String(regen.status)}):\n${regen.stderr}`);
    }
    const regenBuf = readFileSync(regenPath);
    const committedBuf = readFileSync(headerPath);
    let diffBytes = Math.abs(regenBuf.length - committedBuf.length);
    const minLen = Math.min(regenBuf.length, committedBuf.length);
    for (let i = 0; i < minLen; i++) {
      if (regenBuf[i] !== committedBuf[i]) diffBytes += 1;
    }

    const includeFlag = `-I${join(repoRoot, 'crates/lighttracker-c/include')}`;
    const c99SyntaxOk =
      runUtf8(
        'cc',
        ['-std=c99', '-Wall', '-Wextra', '-Wpedantic', '-Werror', '-x', 'c', '-fsyntax-only', headerPath],
        { cwd: dir },
      ).status === 0;
    const cpp17SyntaxOk =
      runUtf8(
        'c++',
        ['-std=c++17', '-Wall', '-Wextra', '-Wpedantic', '-Werror', '-x', 'c++', '-fsyntax-only', headerPath],
        { cwd: dir },
      ).status === 0;

    const doublePath = join(dir, 'double.c');
    writeFileSync(doublePath, '#include "lighttracker.h"\n#include "lighttracker.h"\nint main(void) { return 0; }\n', 'utf8');
    const doubleIncludeC99Ok =
      runUtf8(
        'cc',
        ['-std=c99', '-Wall', '-Wextra', '-Wpedantic', '-Werror', includeFlag, '-fsyntax-only', doublePath],
        { cwd: dir },
      ).status === 0;
    const doubleIncludeCpp17Ok =
      runUtf8(
        'c++',
        ['-std=c++17', '-Wall', '-Wextra', '-Wpedantic', '-Werror', includeFlag, '-x', 'c++', '-fsyntax-only', doublePath],
        { cwd: dir },
      ).status === 0;

    const noGuardDir = join(dir, 'no-guard');
    mkdirSync(noGuardDir, { recursive: true });
    const strippedHeader = committedHeader.replace(/#ifdef __cplusplus[\s\S]*?#endif[^\n]*\n/g, '');
    if (strippedHeader === committedHeader) {
      throw new Error('failed to strip __cplusplus guard blocks from header');
    }
    writeFileSync(join(noGuardDir, 'lighttracker.h'), strippedHeader, 'utf8');
    const cppUnit = join(noGuardDir, 'no_guard.cpp');
    writeFileSync(
      cppUnit,
      '#include "lighttracker.h"\nint main() { return lt_interface_version() == LT_INTERFACE_VERSION ? 0 : 1; }\n',
      'utf8',
    );
    const missingCppGuardSyntaxOk =
      runUtf8('c++', ['-std=c++17', `-I${noGuardDir}`, '-fsyntax-only', cppUnit], { cwd: dir }).status === 0;
    const missingGuardLink = runUtf8(
      'c++',
      ['-std=c++17', `-I${noGuardDir}`, cppUnit, stagedStatic, ...C_NATIVE_STATIC_LIBS, '-o', join(dir, 'no_guard_bin')],
      { cwd: dir },
    );
    const missingCppGuardLinkFailed =
      missingGuardLink.status !== 0 && /undefined reference/i.test(missingGuardLink.stderr);

    const formats = defaultFormatRows();
    const canonical = canonicalizeCLibraryAbi({ headerText: committedHeader, formats });
    const committedAbiPinMatches = canonical.pinText === committedAbiPin;

    const nmShared = runUtf8('nm', ['-D', '--defined-only', stagedShared], { cwd: dir });
    if (nmShared.status !== 0) {
      throw new Error(`nm -D failed on ${stagedShared}: ${nmShared.stderr}`);
    }
    const sharedSyms = parseNmDefinedDynamicSymbols(nmShared.stdout);
    const sharedExactMatch = arraysEqual(sharedSyms, canonical.declaredFunctions);

    const nmFault = runUtf8('nm', ['-D', '--defined-only', stagedFaultShared], { cwd: dir });
    if (nmFault.status !== 0) {
      throw new Error(`nm -D failed on ${stagedFaultShared}: ${nmFault.stderr}`);
    }
    const faultSyms = parseNmDefinedDynamicSymbols(nmFault.stdout);
    const faultSharedExactMatch = arraysEqual(faultSyms, canonical.declaredFunctions);

    const nmStatic = runUtf8('nm', ['--defined-only', stagedStatic], { cwd: dir });
    if (nmStatic.status !== 0) {
      throw new Error(`nm failed on ${stagedStatic}: ${nmStatic.stderr}`);
    }
    const staticTextSyms = parseNmDefinedStaticTextSymbols(nmStatic.stdout);
    const staticContainsAllDeclared = canonical.declaredFunctions.every((fn) => staticTextSyms.has(fn));

    const widenedHeader = committedHeader.replace(
      'int32_t lt_format_media_type_count(uint32_t format_index,',
      'int32_t lt_format_media_type_count(uint64_t format_index,',
    );
    const abiPinDetectsWidenParam =
      widenedHeader !== committedHeader &&
      canonicalizeCLibraryAbi({ headerText: widenedHeader, formats }).pinText !== canonical.pinText;

    const removedHeader = committedHeader.replace('uint32_t lt_probe_settling_bytes(void);', '');
    const abiPinDetectsRemoveFn =
      removedHeader !== committedHeader &&
      canonicalizeCLibraryAbi({ headerText: removedHeader, formats }).pinText !== canonical.pinText;

    const changedCodeHeader = committedHeader.replace('#define LT_ERR_NULL 1', '#define LT_ERR_NULL 99');
    const abiPinDetectsCodeChange =
      changedCodeHeader !== committedHeader &&
      canonicalizeCLibraryAbi({ headerText: changedCodeHeader, formats }).pinText !== canonical.pinText;

    const reorderedFormats: readonly HeaderFormatRow[] = [
      ...formats.slice(6, 7),
      ...formats.slice(0, 6),
      ...formats.slice(7),
    ];
    const abiPinDetectsFormatReorder =
      canonicalizeCLibraryAbi({ headerText: committedHeader, formats: reorderedFormats }).pinText !== canonical.pinText;

    const rewordedHeader = committedHeader.replace('Call succeeded.', 'Operation completed cleanly.');
    const abiPinIgnoresCommentReword =
      rewordedHeader !== committedHeader &&
      canonicalizeCLibraryAbi({ headerText: rewordedHeader, formats }).pinText === canonical.pinText;

    const d1 = 'uint32_t lt_interface_version(void);';
    const d2 = 'uint32_t lt_format_count(void);';
    const swappedHeader = committedHeader
      .replace(d1, '__DECL_SWAP_TMP__')
      .replace(d2, d1)
      .replace('__DECL_SWAP_TMP__', d2);
    const abiPinIgnoresDeclSwap =
      swappedHeader !== committedHeader &&
      canonicalizeCLibraryAbi({ headerText: swappedHeader, formats }).pinText === canonical.pinText;

    return {
      regenerationDiffBytes: diffBytes,
      c99SyntaxOk,
      cpp17SyntaxOk,
      doubleIncludeC99Ok,
      doubleIncludeCpp17Ok,
      missingCppGuardSyntaxOk,
      missingCppGuardLinkFailed,
      declaredFunctionCount: canonical.declaredFunctions.length,
      sharedSymbolCount: sharedSyms.length,
      sharedExactMatch,
      faultSharedExactMatch,
      staticContainsAllDeclared,
      committedAbiPinMatches,
      abiPinDetectsWidenParam,
      abiPinDetectsRemoveFn,
      abiPinDetectsCodeChange,
      abiPinDetectsFormatReorder,
      abiPinIgnoresCommentReword,
      abiPinIgnoresDeclSwap,
    };
  });
}

function extractWavDataChunk(wav: Buffer): Buffer {
  if (wav.length < 44 || wav.toString('ascii', 0, 4) !== 'RIFF' || wav.toString('ascii', 8, 12) !== 'WAVE') {
    throw new Error('invalid WAV header');
  }
  let off = 12;
  while (off + 8 <= wav.length) {
    const id = wav.toString('ascii', off, off + 4);
    const size = wav.readUInt32LE(off + 4);
    const start = off + 8;
    const end = start + size;
    if (id === 'data') {
      return wav.subarray(start, end);
    }
    off = end + (size % 2);
  }
  throw new Error('missing WAV data chunk');
}

function renderEngineInterleavedF32(bytes: Uint8Array, sampleRate: number, modFilter: ModFilter = DEFAULT_MOD_FILTER): Buffer {
  const opened = getShippedHost().openSong(bytes);
  if (!opened.ok) {
    throw new Error(`engine host failed to open corpus entry: ${opened.error.kind}`);
  }
  const song = opened.value;
  try {
    const pass = song.measure(sampleRate);
    const totalFrames = pass.frames;
    const eng = song.engine({ sampleRate, mode: 'pass' });
    try {
      eng.setModFilter(modFilter);
      const interleaved = new Float32Array(totalFrames * 2);
      const left = new Float32Array(EXPORT_BLOCK_FRAMES);
      const right = new Float32Array(EXPORT_BLOCK_FRAMES);
      let written = 0;
      while (written < totalFrames) {
        const chunk = Math.min(EXPORT_BLOCK_FRAMES, totalFrames - written);
        eng.render(left, right, chunk, 0);
        for (let i = 0; i < chunk; i++) {
          interleaved[(written + i) * 2] = left[i] ?? 0;
          interleaved[(written + i) * 2 + 1] = right[i] ?? 0;
        }
        written += chunk;
      }
      return Buffer.from(interleaved.buffer, interleaved.byteOffset, interleaved.byteLength);
    } finally {
      eng.free();
    }
  } finally {
    song.free();
  }
}

export function verifyStandinAndCppParity(options: CLibraryOptions): StandinAndCppParityResult {
  const { repoRoot } = options;
  ensureFixturesMaterialized(repoRoot);
  const standinSrcPath = join(repoRoot, 'crates/lighttracker-c/examples/standin.c');
  const cppSrcPath = join(repoRoot, 'crates/lighttracker-c/tests/cpp_smoke.cpp');
  const headerPath = join(repoRoot, 'crates/lighttracker-c/include/lighttracker.h');
  const flagsPath = requireStagedArtifact(repoRoot, 'lighttracker-c-build-flags.txt');
  const standinStatic = requireStagedArtifact(repoRoot, 'standin-static');
  const standinShared = requireStagedArtifact(repoRoot, 'standin-shared');
  const cppSmokeStatic = requireStagedArtifact(repoRoot, 'cpp-smoke-static');
  const cppSmokeShared = requireStagedArtifact(repoRoot, 'cpp-smoke-shared');
  const cliBin = requireStagedArtifact(repoRoot, 'lighttracker');

  const standinSrc = readFileSync(standinSrcPath, 'utf8');
  const unexpectedStandinIncludes: string[] = [];
  let sawLighttrackerHeader = false;
  for (const rawLine of standinSrc.replaceAll('\r\n', '\n').split('\n')) {
    const line = rawLine.trim();
    if (!line.startsWith('#include')) continue;
    const local = /^#include\s+"([^"]+)"$/.exec(line);
    const sys = /^#include\s+<([^>]+)>$/.exec(line);
    if (local?.[1] === 'lighttracker.h') {
      sawLighttrackerHeader = true;
    } else if (sys?.[1] !== undefined && ALLOWED_STANDIN_STD_HEADERS.has(sys[1])) {
      continue;
    } else {
      unexpectedStandinIncludes.push(line);
    }
  }
  const standinIncludesClean = sawLighttrackerHeader && unexpectedStandinIncludes.length === 0;

  const flagsText = readFileSync(flagsPath, 'utf8');
  const rustcLine =
    flagsText
      .replaceAll('\r\n', '\n')
      .split('\n')
      .find((line) => line.startsWith('rustc_cmd='))
      ?.slice('rustc_cmd='.length) ?? '';
  const shippedFlagsHaveLto = /-C lto(?:\b|=)/.test(rustcLine);
  const shippedFlagsHaveOverflowChecks = rustcLine.includes('-C overflow-checks=on');
  const shippedFlagsAvoidPanicAbort = rustcLine.length > 0 && !rustcLine.includes('-C panic=abort');

  return withTempDir('standin-parity', (dir) => {
    const corpusDir = join(dir, 'corpus');
    const wavDir = join(dir, 'wavs');
    const corpusPaths = writeCorpus(corpusDir);

    const cliBatch = runUtf8(cliBin, ['render', corpusDir, '--into', wavDir], { cwd: dir });
    if (cliBatch.status !== 0) {
      throw new Error(`lighttracker render batch failed (${String(cliBatch.status)}):\n${cliBatch.stderr}`);
    }

    const abiPinText = readFileSync(join(repoRoot, 'crates/lighttracker-c/abi-pin.txt'), 'utf8');
    const pinnedInterface = /^interface_version=(\d+)$/m.exec(abiPinText)?.[1];
    if (pinnedInterface === undefined) {
      throw new Error('crates/lighttracker-c/abi-pin.txt missing interface_version');
    }
    const fmtStatic = runUtf8(standinStatic, ['formats'], { cwd: dir });
    const fmtShared = runUtf8(standinShared, ['formats'], { cwd: dir });
    const formatsOutputMatchesStaticAndShared =
      fmtStatic.status === 0 &&
      fmtShared.status === 0 &&
      fmtStatic.stdout === fmtShared.stdout &&
      fmtStatic.stdout.includes(`interface_version=${pinnedInterface}\n`) &&
      fmtStatic.stdout.includes('settling_bytes=1084\n') &&
      fmtStatic.stdout.includes('stereo_separation=0.0,100.0,200.0\n') &&
      fmtStatic.stdout.includes('gain_db=-40.0,0.0,20.0\n') &&
      fmtStatic.stdout.includes('interpolation=none,linear,cubic default=linear\n') &&
      fmtStatic.stdout.includes('mod_filter=off,a500,a1200 default=off\n') &&
      fmtStatic.stdout.includes('extensions=xm,s3m,mtm,stm,ult,far,it,mod,669\n') &&
      fmtStatic.stdout.includes('media_types=audio/x-xm,audio/xm,audio/x-s3m,audio/s3m,audio/x-mtm,audio/x-stm,audio/x-ult,audio/x-far,audio/x-it,audio/x-mod,audio/mod,audio/x-669\n');

    const demoPath = join(repoRoot, 'web/public/demo.xm');
    const probeFull = runUtf8(standinStatic, ['probe', demoPath], { cwd: dir });
    const probeZero = runUtf8(standinStatic, ['probe', demoPath, '0'], { cwd: dir });
    const probeSettled = runUtf8(standinStatic, ['probe', demoPath, '1084'], { cwd: dir });
    const infoOut = runUtf8(standinShared, ['info', demoPath, '--rate', '48000'], { cwd: dir });
    const probeAndInfoVerified =
      probeFull.status === 0 &&
      probeFull.stdout.trim() === 'result=yes format=0 short=xm' &&
      probeZero.status === 0 &&
      probeZero.stdout.trim() === 'result=more' &&
      probeSettled.status === 0 &&
      probeSettled.stdout.trim() === 'result=yes format=0 short=xm' &&
      infoOut.status === 0 &&
      infoOut.stdout.includes('format=0 (xm)\n') &&
      infoOut.stdout.includes('songs=') &&
      infoOut.stdout.includes('message_lines=') &&
      infoOut.stdout.includes('pass_frames=') &&
      infoOut.stdout.includes('order_rows=');

    const ctrlRun = runBytes(
      standinStatic,
      [
        'render',
        demoPath,
        '--format',
        'f32',
        '--block',
        '512',
        '--song',
        '0',
        '--interp',
        'cubic',
        '--gain-db',
        '-3',
        '--mode',
        'loop',
        '--max-frames',
        '2048',
        '--stereo',
        '50',
        '--mute',
        '0',
        '--seek-order',
        '0',
        '--seek-row',
        '0',
        '--seek-frame',
        '0',
        '--position',
      ],
      { cwd: dir },
    );
    const ctrlStderr = ctrlRun.stderr.toString('utf8');
    const controlsSeekAndPositionVerified =
      ctrlRun.status === 0 &&
      ctrlRun.stdout.length === 2048 * 2 * 4 &&
      /position frame=\d+ ended=0 order=\d+ pattern=\d+ row=\d+ speed=\d+ tempo=\d+\.\d+ loops=\d+/.test(ctrlStderr);

    const sepWavPath = join(dir, 'demo-sep-33.3.wav');
    const cliSep = runUtf8(
      cliBin,
      ['render', demoPath, '--stereo-separation', '33.3', '--output', sepWavPath],
      { cwd: dir },
    );
    const standinSep = runBytes(
      standinShared,
      ['render', demoPath, '--format', 'i16', '--block', '333', '--stereo', '33.3'],
      { cwd: dir },
    );
    const stereoSeparationMatchesCliWav =
      cliSep.status === 0 &&
      standinSep.status === 0 &&
      Buffer.compare(standinSep.stdout, extractWavDataChunk(readFileSync(sepWavPath))) === 0;

    const craftedBlocks = ['1', '7', '128', '4096', '8192'] as const;
    let f32StaticSharedMismatchCount = 0;
    let f32EngineMismatchCount = 0;
    let i16StaticSharedMismatchCount = 0;
    let i16CliWavMismatchCount = 0;

    for (let idx = 0; idx < CORPUS.length; idx++) {
      const entry = CORPUS[idx];
      const filePath = corpusPaths[idx];
      if (entry === undefined || filePath === undefined) continue;
      const b1 = entry.kind === 'reference' ? '8192' : (craftedBlocks[idx % craftedBlocks.length] ?? '4096');
      const b2 = entry.kind === 'reference' ? '4096' : (craftedBlocks[(idx + 2) % craftedBlocks.length] ?? '128');

      const f32Static = runBytes(standinStatic, ['render', filePath, '--format', 'f32', '--block', b1], { cwd: dir });
      const f32Shared = runBytes(standinShared, ['render', filePath, '--format', 'f32', '--block', b2], { cwd: dir });
      if (f32Static.status !== 0 || f32Shared.status !== 0 || Buffer.compare(f32Static.stdout, f32Shared.stdout) !== 0) {
        f32StaticSharedMismatchCount += 1;
      }
      const refF32 = renderEngineInterleavedF32(entry.bytes(), 48_000);
      if (Buffer.compare(f32Static.stdout, refF32) !== 0) {
        f32EngineMismatchCount += 1;
      }
      if (entry.format === 'mod') {
        const modFilter = idx % 2 === 0 ? 'a500' : 'a1200';
        const modFilterF32 = runBytes(standinShared, ['render', filePath, '--format', 'f32', '--block', b1, '--mod-filter', modFilter], { cwd: dir });
        if (modFilterF32.status !== 0 || Buffer.compare(modFilterF32.stdout, renderEngineInterleavedF32(entry.bytes(), 48_000, modFilter)) !== 0) {
          f32EngineMismatchCount += 1;
        }
      }

      const i16Static = runBytes(standinStatic, ['render', filePath, '--format', 'i16', '--block', b1], { cwd: dir });
      const i16Shared = runBytes(standinShared, ['render', filePath, '--format', 'i16', '--block', b2], { cwd: dir });
      if (i16Static.status !== 0 || i16Shared.status !== 0 || Buffer.compare(i16Static.stdout, i16Shared.stdout) !== 0) {
        i16StaticSharedMismatchCount += 1;
      }
      const wavName = entry.fileName.replace(/\.[^.]+$/, '.wav');
      const cliData = extractWavDataChunk(readFileSync(join(wavDir, wavName)));
      if (Buffer.compare(i16Static.stdout, cliData) !== 0) {
        i16CliWavMismatchCount += 1;
      }
    }

    const cppStaticRes = runUtf8(cppSmokeStatic, [demoPath], { cwd: dir });
    const cppSharedRes = runUtf8(cppSmokeShared, [demoPath], { cwd: dir });
    const cppSmokeStaticPassed =
      cppStaticRes.status === 0 && cppStaticRes.stdout.includes('CPP_SMOKE_PASS called=49');
    const cppSmokeSharedPassed =
      cppSharedRes.status === 0 && cppSharedRes.stdout.includes('CPP_SMOKE_PASS called=49');

    const canonical = canonicalizeCLibraryAbi({
      headerText: readFileSync(headerPath, 'utf8'),
      formats: defaultFormatRows(),
    });
    const cppSrc = readFileSync(cppSrcPath, 'utf8');
    const cppSmokeCallsAllDeclaredFunctions = canonical.declaredFunctions.every((fn) =>
      new RegExp(`\\b${fn}\\s*\\(`).test(cppSrc),
    );

    return {
      standinIncludesClean,
      unexpectedStandinIncludes,
      shippedFlagsHaveLto,
      shippedFlagsHaveOverflowChecks,
      shippedFlagsAvoidPanicAbort,
      formatsOutputMatchesStaticAndShared,
      probeAndInfoVerified,
      controlsSeekAndPositionVerified,
      stereoSeparationMatchesCliWav,
      corpusCheckedCount: CORPUS.length,
      f32StaticSharedMismatchCount,
      f32EngineMismatchCount,
      i16StaticSharedMismatchCount,
      i16CliWavMismatchCount,
      cppSmokeStaticPassed,
      cppSmokeSharedPassed,
      cppSmokeCallsAllDeclaredFunctions,
    };
  });
}

export function verifyCHarnessGuardsThreadsAndFault(options: CLibraryOptions): CHarnessGuardsThreadsFaultResult {
  const { repoRoot } = options;
  ensureFixturesMaterialized(repoRoot);
  const harnessStatic = requireStagedArtifact(repoRoot, 'c-harness-static');
  const harnessShared = requireStagedArtifact(repoRoot, 'c-harness-shared');
  const harnessFault = requireStagedArtifact(repoRoot, 'c-harness-fault');
  const harnessOverflow = requireStagedArtifact(repoRoot, 'c-harness-overflow');

  return withTempDir('c-harness', (dir) => {
    const corpusDir = join(dir, 'corpus');
    const corpusPaths = writeCorpus(corpusDir);
    const craftedXmIdx = CORPUS.findIndex((entry) => entry.kind === 'crafted' && entry.format === 'xm');
    const craftedS3mIdx = CORPUS.findIndex((entry) => entry.kind === 'crafted' && entry.format === 's3m');
    const fileA = (craftedXmIdx >= 0 ? corpusPaths[craftedXmIdx] : undefined) ?? join(repoRoot, 'web/public/demo.xm');
    const fileB = (craftedS3mIdx >= 0 ? corpusPaths[craftedS3mIdx] : undefined) ?? join(repoRoot, 'web/public/demo.xm');

    const guardedStatic = runUtf8(harnessStatic, ['guarded', corpusDir], { cwd: dir });
    const guardedShared = runUtf8(harnessShared, ['guarded', corpusDir], { cwd: dir });
    const mStatic = /GUARDED_PASS files=(\d+)/.exec(guardedStatic.stdout);
    const mShared = /GUARDED_PASS files=(\d+)/.exec(guardedShared.stdout);
    const filesStatic = mStatic?.[1] !== undefined ? Number(mStatic[1]) : 0;
    const filesShared = mShared?.[1] !== undefined ? Number(mShared[1]) : 0;

    const overF32 = runUtf8(harnessOverflow, ['guarded-overflow', fileA, 'f32'], { cwd: dir });
    const overI16 = runUtf8(harnessOverflow, ['guarded-overflow', fileA, 'i16'], { cwd: dir });

    const threadsStatic = runUtf8(harnessStatic, ['threads', fileA, fileB], { cwd: dir });
    const threadsShared = runUtf8(harnessShared, ['threads', fileA, fileB], { cwd: dir });

    const faultRun = runUtf8(harnessFault, ['fault', fileA], { cwd: dir });

    return {
      guardedStaticPassed: guardedStatic.status === 0 && filesStatic === CORPUS.length,
      guardedSharedPassed: guardedShared.status === 0 && filesShared === CORPUS.length,
      guardedFilesVerified: Math.min(filesStatic, filesShared),
      overflowF32Signal: overF32.signal,
      overflowI16Signal: overI16.signal,
      threadsStaticPassed: threadsStatic.status === 0 && threadsStatic.stdout.includes('THREADS_PASS'),
      threadsSharedPassed: threadsShared.status === 0 && threadsShared.stdout.includes('THREADS_PASS'),
      faultHarnessPassed: faultRun.status === 0 && faultRun.stdout.includes('FAULT_PASS'),
      faultPrintedPanicToStderr: faultRun.stderr.includes('injected boundary fault'),
    };
  });
}

function buildPathWithoutTool(dir: string, excludedTool: string): string {
  const binDir = join(dir, 'no-tool-bin');
  mkdirSync(binDir, { recursive: true });
  const seen = new Set<string>();
  for (const rawEntry of (process.env['PATH'] ?? '').split(delimiter)) {
    if (rawEntry.length === 0 || !existsSync(rawEntry)) continue;
    let entries: string[];
    try {
      entries = readdirSync(rawEntry);
    } catch {
      continue;
    }
    for (const name of entries) {
      if (name === excludedTool || seen.has(name)) continue;
      const full = join(rawEntry, name);
      const st = statSync(full, { throwIfNoEntry: false });
      if (st === undefined || st.isDirectory()) continue;
      seen.add(name);
      try {
        symlinkSync(full, join(binDir, name));
      } catch {
        continue;
      }
    }
  }
  return binDir;
}

export function verifyReadmeCommandsAndGateToolCheck(options: CLibraryOptions): ReadmeAndGateToolResult {
  const { repoRoot } = options;
  const readme = readFileSync(join(repoRoot, 'README.md'), 'utf8').replaceAll('\r\n', '\n');
  const sectionStart = readme.indexOf('\n## C library\n');
  if (sectionStart < 0) {
    throw new Error('missing ## C library section in README.md');
  }
  const nextHeading = readme.indexOf('\n## ', sectionStart + 1);
  const section = nextHeading >= 0 ? readme.slice(sectionStart + 1, nextHeading) : readme.slice(sectionStart + 1);

  const callsIdx = section.indexOf('### Decoder call sequence');
  const limitsIdx = section.indexOf('### What the library does not do');
  const buildIdx = section.indexOf('### Building and linking');
  const callsAndLimitsPrecedingBuild =
    callsIdx >= 0 && limitsIdx >= 0 && buildIdx >= 0 && callsIdx < buildIdx && limitsIdx < buildIdx;

  const commands: string[] = [];
  let inBashFence = false;
  for (const rawLine of section.split('\n')) {
    const trimmed = rawLine.trim();
    if (!inBashFence) {
      if (trimmed === '```bash') {
        inBashFence = true;
      }
      continue;
    }
    if (trimmed === '```') {
      inBashFence = false;
      continue;
    }
    if (trimmed.length > 0 && !trimmed.startsWith('#')) {
      commands.push(trimmed);
    }
  }

  return withTempDir('readme-and-gate', (dir) => {
    const workDir = join(dir, 'work');
    mkdirSync(join(workDir, 'crates'), { recursive: true });
    for (const topFile of ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml'] as const) {
      symlinkSync(join(repoRoot, topFile), join(workDir, topFile));
    }
    symlinkSync(join(repoRoot, 'web'), join(workDir, 'web'));

    for (const crateName of readdirSync(join(repoRoot, 'crates'))) {
      const srcPath = join(repoRoot, 'crates', crateName);
      const dstPath = join(workDir, 'crates', crateName);
      if (crateName === 'lighttracker-c') {
        cpSync(srcPath, dstPath, { recursive: true });
      } else {
        symlinkSync(srcPath, dstPath);
      }
    }

    const cmdEnv: NodeJS.ProcessEnv = {
      ...process.env,
      ...(hasCachedCargoRegistry(repoRoot) ? { CARGO_NET_OFFLINE: 'true' } : {}),
    };

    const readmeCommandFailures: string[] = [];
    let readmeCommandsExecuted = 0;
    let nmPluginStdout = '';
    for (const cmdLine of commands) {
      const r = runUtf8('bash', ['-ceu', cmdLine], { cwd: workDir, env: cmdEnv });
      readmeCommandsExecuted += 1;
      if (r.status !== 0) {
        readmeCommandFailures.push(`${cmdLine} -> exit ${String(r.status)}: ${r.stderr.trim()}`);
      } else if (cmdLine.startsWith('nm -D --defined-only libmy_plugin.so')) {
        nmPluginStdout = r.stdout;
      }
    }

    const committedHeader = readFileSync(join(repoRoot, 'crates/lighttracker-c/include/lighttracker.h'));
    const regenHeader = readFileSync(join(workDir, 'crates/lighttracker-c/include/lighttracker.h'));
    const readmeRegeneratedHeaderIdentical = Buffer.compare(committedHeader, regenHeader) === 0;

    const excludedLibsPluginExports = parseNmDefinedDynamicSymbols(nmPluginStdout);
    const excludedLibsLeakedLtSymbols = excludedLibsPluginExports.filter((sym) => sym.startsWith('lt_'));

    const filteredPath = buildPathWithoutTool(dir, 'cbindgen');
    const missingGate = runUtf8(process.execPath, [join(repoRoot, 'scripts/rust-gate.ts')], {
      cwd: repoRoot,
      env: { ...process.env, PATH: filteredPath },
    });

    return {
      callsAndLimitsPrecedingBuild,
      readmeCommandsExecuted,
      readmeCommandFailures,
      readmeRegeneratedHeaderIdentical,
      excludedLibsPluginExports,
      excludedLibsLeakedLtSymbols,
      gateMissingCbindgenExitCode: missingGate.status,
      gateMissingCbindgenNamedTool: /cbindgen/i.test(missingGate.stderr),
    };
  });
}
