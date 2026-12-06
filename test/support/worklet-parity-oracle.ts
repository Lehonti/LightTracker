import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, posix, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import {
  MOD_FILTERS,
  INTERPOLATION_MODES,
  PLAY_AS_MODES,
  PROCESSOR_NAME,
  type ModFilter,
  type ChannelView,
  type EngineView,
  type FromEngine,
  type InterpolationMode,
  type PlayAs,
  type PlaybackMode,
  type ToEngine,
} from '../../web/src/lib/engine/protocol.ts';
import type { ModuleError } from '../../web/src/lib/module.ts';
import { unreachable } from '../../web/src/lib/result.ts';
import { shippedHostLiveSessions, type SongSession } from '../../web/src/lib/wasm-host.ts';
import { CORPUS, writeCorpus } from './corpus.ts';
import { getShippedHost } from './wasm-host.ts';

const SAMPLE_RATE = 48_000;
const QUANTUM_FRAMES = 128;
const DELAYED_LOAD_PRE_QUANTA = 10;
const DELAYED_LOAD_WINDOW_QUANTA = 10;
const DEFAULT_SEEDED_WALK_COUNT = 30;
const WALK_SEED = 0x2026_0604;
const CORRUPT_UNKNOWN_INDEX = -1;
const CORRUPT_TRUNCATED_XM_INDEX = -2;
const CORRUPT_UNKNOWN_BYTES = [1, 2, 3] as const;
const CORRUPT_TRUNCATED_XM_BYTES = Array.from(Buffer.from('Extended Module: ', 'ascii'));

const F64_VIEW = new DataView(new ArrayBuffer(8));

function f64BitsHex(value: number): string {
  F64_VIEW.setFloat64(0, value, false);
  const hi = F64_VIEW.getUint32(0, false).toString(16).padStart(8, '0');
  const lo = F64_VIEW.getUint32(4, false).toString(16).padStart(8, '0');
  return `${hi}${lo}`;
}

function sha256File(absPath: string): string {
  return createHash('sha256').update(readFileSync(absPath)).digest('hex');
}

function toPosixRelative(repoRoot: string, absPath: string): string {
  return relative(repoRoot, absPath).replaceAll('\\', '/');
}

function resolveRelativePath(baseDir: string, specifier: string): string | undefined {
  const base = resolve(baseDir, specifier);
  if (existsSync(base)) return base;
  for (const ext of ['.ts', '.mts', '.js', '.mjs']) {
    if (existsSync(`${base}${ext}`)) return `${base}${ext}`;
  }
  return undefined;
}

function resolveImportTargets(fromFile: string, specifier: string): readonly string[] {
  if (!specifier.startsWith('./') && !specifier.startsWith('../')) return [];
  const resolved = resolveRelativePath(dirname(fromFile), specifier);
  return resolved === undefined ? [] : [resolved];
}

function collectTransitiveDependencies(repoRoot: string, roots: readonly string[]): readonly string[] {
  const visited = new Set<string>();
  const queue: string[] = [];
  for (const rel of roots) {
    const abs = resolve(repoRoot, rel);
    if (!existsSync(abs)) {
      throw new Error(`worklet-parity-oracle: missing required source file '${rel}'`);
    }
    const norm = toPosixRelative(repoRoot, abs);
    if (!visited.has(norm)) {
      visited.add(norm);
      queue.push(abs);
    }
  }

  while (queue.length > 0) {
    const current = queue.shift();
    if (current === undefined) break;
    if (!/\.(?:[cm]?[jt]sx?)$/.test(current)) continue;
    const source = readFileSync(current, 'utf8');
    const sf = ts.createSourceFile(current, source, ts.ScriptTarget.Latest, true);
    const visit = (node: ts.Node): void => {
      let spec: string | undefined;
      if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
        spec = node.moduleSpecifier.text;
      } else if (
        ts.isExportDeclaration(node) &&
        node.moduleSpecifier !== undefined &&
        ts.isStringLiteral(node.moduleSpecifier)
      ) {
        spec = node.moduleSpecifier.text;
      } else if (
        ts.isCallExpression(node) &&
        node.expression.kind === ts.SyntaxKind.ImportKeyword &&
        node.arguments.length === 1
      ) {
        const firstArg = node.arguments[0];
        if (firstArg !== undefined && ts.isStringLiteral(firstArg)) {
          spec = firstArg.text;
        }
      }
      if (spec !== undefined) {
        for (const resolved of resolveImportTargets(current, spec)) {
          const norm = toPosixRelative(repoRoot, resolved);
          if (!norm.startsWith('..') && !visited.has(norm)) {
            visited.add(norm);
            queue.push(resolved);
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    ts.forEachChild(sf, visit);
  }

  return [...visited].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

class FakePort {
  onmessage: ((event: { readonly data: ToEngine }) => void) | null = null;
  readonly posted: FromEngine[] = [];
  postMessage(message: FromEngine): void {
    this.posted.push(message);
  }
}

interface WorkletProcessorInitOptions {
  readonly processorOptions?: {
    readonly engineModule?: unknown;
    readonly reportReady?: unknown;
  };
}

interface WorkletProcessorInstance {
  readonly port: FakePort;
  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean;
}

type WorkletProcessorCtor = new (options?: WorkletProcessorInitOptions) => WorkletProcessorInstance;

let cachedProcessorCtor: WorkletProcessorCtor | undefined;

async function loadWorkletProcessorCtor(): Promise<WorkletProcessorCtor> {
  if (cachedProcessorCtor !== undefined) return cachedProcessorCtor;
  let registered: WorkletProcessorCtor | undefined;
  Reflect.set(globalThis, 'sampleRate', SAMPLE_RATE);
  Reflect.set(
    globalThis,
    'AudioWorkletProcessor',
    class {
      readonly port = new FakePort();
    },
  );
  Reflect.set(globalThis, 'registerProcessor', (name: string, ctor: WorkletProcessorCtor) => {
    if (name !== PROCESSOR_NAME) {
      throw new Error(`unexpected processor name '${name}' (expected '${PROCESSOR_NAME}')`);
    }
    registered = ctor;
  });
  await import('../../web/src/scripts/worklet.ts');
  if (registered === undefined) {
    throw new Error('web/src/scripts/worklet.ts did not register a processor');
  }
  cachedProcessorCtor = registered;
  return registered;
}

export type ParityStep =
  | {
      readonly kind: 'load';
      readonly id: number;
      readonly songIndex: number;
      readonly mode: PlaybackMode;
      // Absent: 0; out-of-range plays 0 on both sides.
      readonly song?: number;
      readonly playAs?: PlayAs;
    }
  | { readonly kind: 'unload' }
  | { readonly kind: 'play' }
  | { readonly kind: 'pause' }
  | { readonly kind: 'seek'; readonly order: number; readonly row: number }
  | { readonly kind: 'seekTime'; readonly seconds: number }
  | { readonly kind: 'mute'; readonly channel: number; readonly muted: boolean }
  | { readonly kind: 'mode'; readonly mode: PlaybackMode }
  | { readonly kind: 'stereoSeparation'; readonly percent: number }
  | { readonly kind: 'interpolation'; readonly mode: InterpolationMode }
  | { readonly kind: 'modFilter'; readonly model: ModFilter }
  | { readonly kind: 'render'; readonly quanta: number };

interface SerializedChannelView {
  readonly active: boolean;
  readonly instrument: number | null;
  readonly sampleIndex: number | null;
  readonly positionBits: string;
  readonly stepBits: string;
  readonly levelBits: string;
  readonly panBits: string;
  readonly note: number | null;
  readonly triggeredAt: number | null;
}

interface SerializedEngineView {
  readonly order: number;
  readonly pattern: number;
  readonly row: number;
  readonly rows: number;
  readonly tick: number;
  readonly speed: number;
  readonly tempoBits: string;
  readonly globalVolumeBits: string;
  readonly frames: number;
  readonly secondsBits: string;
  readonly ended: boolean;
  readonly channels: readonly SerializedChannelView[];
}

type SerializedReport =
  | { readonly kind: 'loaded'; readonly id: number; readonly view: SerializedEngineView }
  | { readonly kind: 'view'; readonly id: number; readonly view: SerializedEngineView }
  | { readonly kind: 'ended'; readonly id: number; readonly view: SerializedEngineView }
  | { readonly kind: 'refused'; readonly id: number; readonly errorKind: string };

interface SerializedScenario {
  readonly name: string;
  readonly steps: readonly ParityStep[];
  readonly reportsAfterStep: readonly number[];
  readonly reports: readonly SerializedReport[];
}

interface SelectedCorpusSong {
  readonly id: string;
  readonly format: string;
  readonly fileName: string;
  readonly channels: number;
  readonly orders: number;
  readonly durationSeconds: number;
  readonly bytes: Uint8Array;
}

interface OracleFileHash {
  readonly path: string;
  readonly sha256: string;
}

export interface WorkletParityOracleDocument {
  readonly schemaVersion: 1;
  readonly sampleRate: number;
  readonly quantumFrames: number;
  readonly walkSeed: number;
  readonly fileHashes: readonly OracleFileHash[];
  readonly corpusSongs: readonly {
    readonly id: string;
    readonly format: string;
    readonly fileName: string;
    readonly sha256: string;
    readonly channels: number;
    readonly orders: number;
    readonly durationSeconds: number;
  }[];
  readonly corruptUnknownBytes: readonly number[];
  readonly corruptTruncatedXmBytes: readonly number[];
  readonly scripted: SerializedScenario;
  readonly delayedLoad: SerializedScenario;
  readonly seededWalks: readonly SerializedScenario[];
}

function serializeChannel(ch: ChannelView): SerializedChannelView {
  return {
    active: ch.active,
    instrument: ch.instrument ?? null,
    sampleIndex: ch.sampleIndex ?? null,
    positionBits: f64BitsHex(ch.position),
    stepBits: f64BitsHex(ch.step),
    levelBits: f64BitsHex(ch.level),
    panBits: f64BitsHex(ch.pan),
    note: ch.note ?? null,
    triggeredAt: ch.triggeredAt ?? null,
  };
}

function serializeView(view: EngineView): SerializedEngineView {
  return {
    order: view.order,
    pattern: view.pattern,
    row: view.row,
    rows: view.rows,
    tick: view.tick,
    speed: view.speed,
    tempoBits: f64BitsHex(view.tempo),
    globalVolumeBits: f64BitsHex(view.globalVolume),
    frames: view.frames,
    secondsBits: f64BitsHex(view.seconds),
    ended: view.ended,
    channels: view.channels.map(serializeChannel),
  };
}

function errorKindOf(error: ModuleError): string {
  switch (error.kind) {
    case 'unknownFormat':
      return 'unknownFormat';
    case 'tooLarge':
      return 'tooLarge';
    case 'refused':
      return 'refused';
    default:
      return unreachable(error);
  }
}

function serializeReport(report: FromEngine): SerializedReport {
  switch (report.kind) {
    case 'loaded':
      return { kind: 'loaded', id: report.id, view: serializeView(report.view) };
    case 'view':
      return { kind: 'view', id: report.id, view: serializeView(report.view) };
    case 'ended':
      return { kind: 'ended', id: report.id, view: serializeView(report.view) };
    case 'refused':
      return { kind: 'refused', id: report.id, errorKind: errorKindOf(report.error) };
    default:
      return unreachable(report);
  }
}

function ownedArrayBufferBytes(src: Uint8Array | readonly number[]): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(new ArrayBuffer(src.length));
  out.set(src);
  return out;
}

function hasNonZeroSample(buf: Float32Array): boolean {
  for (const sample of buf) {
    if (sample !== 0) return true;
  }
  return false;
}

function hasAudibleDelayedLoadWindows(song: SongSession, passFrames: number): boolean {
  const requiredFrames = (DELAYED_LOAD_PRE_QUANTA + DELAYED_LOAD_WINDOW_QUANTA) * QUANTUM_FRAMES;
  if (passFrames < requiredFrames) return false;
  const engine = song.engine({ sampleRate: SAMPLE_RATE, mode: 'pass', snapshotFrames: 'none' });
  try {
    const left = new Float32Array(QUANTUM_FRAMES);
    const right = new Float32Array(QUANTUM_FRAMES);
    let preAudible = false;
    for (let q = 0; q < DELAYED_LOAD_PRE_QUANTA; q++) {
      left.fill(0);
      right.fill(0);
      engine.render(left, right, QUANTUM_FRAMES, 0);
      if (hasNonZeroSample(left) || hasNonZeroSample(right)) {
        preAudible = true;
      }
    }
    if (!preAudible) return false;
    let windowAudible = false;
    for (let q = 0; q < DELAYED_LOAD_WINDOW_QUANTA; q++) {
      left.fill(0);
      right.fill(0);
      engine.render(left, right, QUANTUM_FRAMES, 0);
      if (hasNonZeroSample(left) || hasNonZeroSample(right)) {
        windowAudible = true;
      }
    }
    return windowAudible;
  } finally {
    engine.free();
  }
}

function verifyDelayedLoadSongAudible(
  ProcessorCtor: WorkletProcessorCtor,
  engineModule: WebAssembly.Module,
  song: SelectedCorpusSong,
): void {
  const proc = new ProcessorCtor({ processorOptions: { engineModule } });
  const receive = proc.port.onmessage;
  if (receive === null) throw new Error('TrackerProcessor did not install port.onmessage');
  const left = new Float32Array(QUANTUM_FRAMES);
  const right = new Float32Array(QUANTUM_FRAMES);
  try {
    receive({ data: { kind: 'load', id: 101, bytes: ownedArrayBufferBytes(song.bytes), mode: 'pass', song: 0, playAs: 'tracker' } });
    receive({ data: { kind: 'play' } });
    let preAudible = false;
    for (let q = 0; q < DELAYED_LOAD_PRE_QUANTA; q++) {
      left.fill(0);
      right.fill(0);
      proc.process([], [[left, right]]);
      if (hasNonZeroSample(left) || hasNonZeroSample(right)) {
        preAudible = true;
      }
    }
    if (!preAudible) {
      throw new Error(
        `worklet-parity-oracle: delayedLoad song '${song.id}' rendered silence across initial ${String(DELAYED_LOAD_PRE_QUANTA)} quanta`,
      );
    }
    const reportsBeforeWindow = proc.port.posted.length;
    let windowAudible = false;
    for (let q = 0; q < DELAYED_LOAD_WINDOW_QUANTA; q++) {
      left.fill(0);
      right.fill(0);
      proc.process([], [[left, right]]);
      if (hasNonZeroSample(left) || hasNonZeroSample(right)) {
        windowAudible = true;
      }
    }
    if (!windowAudible) {
      throw new Error(
        `worklet-parity-oracle: delayedLoad song '${song.id}' rendered silence across uninterrupted delayed-load window`,
      );
    }
    if (proc.port.posted.length <= reportsBeforeWindow) {
      throw new Error(
        `worklet-parity-oracle: delayedLoad song '${song.id}' emitted 0 reports across uninterrupted ${String(DELAYED_LOAD_WINDOW_QUANTA)}-quantum window`,
      );
    }
  } finally {
    receive({ data: { kind: 'unload' } });
  }
}

function selectCorpusSongs(): readonly SelectedCorpusSong[] {
  const host = getShippedHost();
  const preferredFormats = ['xm', 's3m', 'mod', 'mtm'] as const;
  const selected: SelectedCorpusSong[] = [];
  const usedIds = new Set<string>();

  for (const format of preferredFormats) {
    let best: SelectedCorpusSong | undefined;
    for (const entry of CORPUS) {
      if (entry.format !== format || usedIds.has(entry.id)) continue;
      const bytes = entry.bytes();
      const opened = host.openSong(bytes);
      if (!opened.ok) continue;
      const song = opened.value;
      try {
        const facts = song.facts();
        const pass = song.measure(SAMPLE_RATE, 'none');
        if (
          pass.seconds >= 0.05 &&
          pass.seconds <= 3.5 &&
          facts.module.channels >= 2 &&
          hasAudibleDelayedLoadWindows(song, pass.frames)
        ) {
          if (best === undefined || pass.seconds < best.durationSeconds) {
            best = {
              id: entry.id,
              format: entry.format,
              fileName: entry.fileName,
              channels: facts.module.channels,
              orders: facts.module.orders.length,
              durationSeconds: pass.seconds,
              bytes,
            };
          }
        }
      } finally {
        song.free();
      }
    }
    if (best !== undefined) {
      selected.push(best);
      usedIds.add(best.id);
    }
  }

  if (selected.length < 3) {
    for (const entry of CORPUS) {
      if (usedIds.has(entry.id) || selected.length >= 4) continue;
      const bytes = entry.bytes();
      const opened = host.openSong(bytes);
      if (!opened.ok) continue;
      const song = opened.value;
      try {
        const facts = song.facts();
        const pass = song.measure(SAMPLE_RATE, 'none');
        if (pass.seconds >= 0.05 && pass.seconds <= 5.0) {
          selected.push({
            id: entry.id,
            format: entry.format,
            fileName: entry.fileName,
            channels: facts.module.channels,
            orders: facts.module.orders.length,
            durationSeconds: pass.seconds,
            bytes,
          });
          usedIds.add(entry.id);
        }
      } finally {
        song.free();
      }
    }
  }

  if (selected.length < 3) {
    throw new Error(`worklet-parity-oracle: expected >= 3 valid corpus entries, found ${selected.length}`);
  }
  return selected;
}

function runScenarioOnProcessor(
  ProcessorCtor: WorkletProcessorCtor,
  engineModule: WebAssembly.Module,
  songs: readonly SelectedCorpusSong[],
  name: string,
  steps: readonly ParityStep[],
): SerializedScenario {
  const proc = new ProcessorCtor({ processorOptions: { engineModule } });
  const receive = proc.port.onmessage;
  if (receive === null) throw new Error('TrackerProcessor did not install port.onmessage');
  const left = new Float32Array(QUANTUM_FRAMES);
  const right = new Float32Array(QUANTUM_FRAMES);
  const reportsAfterStep: number[] = [];

  for (const step of steps) {
    switch (step.kind) {
      case 'load': {
        let moduleBytes: Uint8Array<ArrayBuffer>;
        if (step.songIndex === CORRUPT_UNKNOWN_INDEX) {
          moduleBytes = ownedArrayBufferBytes(CORRUPT_UNKNOWN_BYTES);
        } else if (step.songIndex === CORRUPT_TRUNCATED_XM_INDEX) {
          moduleBytes = ownedArrayBufferBytes(CORRUPT_TRUNCATED_XM_BYTES);
        } else {
          const song = songs[step.songIndex];
          if (song === undefined) {
            throw new Error(`scenario '${name}': invalid songIndex ${step.songIndex}`);
          }
          moduleBytes = ownedArrayBufferBytes(song.bytes);
        }
        receive({
          data: {
            kind: 'load',
            id: step.id,
            bytes: moduleBytes,
            mode: step.mode,
            song: step.song ?? 0,
            playAs: step.playAs ?? 'tracker',
          },
        });
        break;
      }
      case 'unload':
        receive({ data: { kind: 'unload' } });
        break;
      case 'play':
        receive({ data: { kind: 'play' } });
        break;
      case 'pause':
        receive({ data: { kind: 'pause' } });
        break;
      case 'seek':
        receive({ data: { kind: 'seek', order: step.order, row: step.row } });
        break;
      case 'seekTime':
        receive({ data: { kind: 'seekTime', seconds: step.seconds } });
        break;
      case 'mute':
        receive({ data: { kind: 'mute', channel: step.channel, muted: step.muted } });
        break;
      case 'mode':
        receive({ data: { kind: 'mode', mode: step.mode } });
        break;
      case 'stereoSeparation':
        receive({ data: { kind: 'stereoSeparation', percent: step.percent } });
        break;
      case 'interpolation':
        receive({ data: { kind: 'interpolation', mode: step.mode } });
        break;
      case 'modFilter':
        receive({ data: { kind: 'modFilter', model: step.model } });
        break;
      case 'render':
        for (let q = 0; q < step.quanta; q++) {
          left.fill(0);
          right.fill(0);
          proc.process([], [[left, right]]);
        }
        break;
      default:
        unreachable(step);
    }
    reportsAfterStep.push(proc.port.posted.length);
  }

  receive({ data: { kind: 'unload' } });
  return {
    name,
    steps,
    reportsAfterStep,
    reports: proc.port.posted.map(serializeReport),
  };
}

function buildScriptedSteps(songs: readonly SelectedCorpusSong[], multiSongIndex: number): readonly ParityStep[] {
  const song1 = songs[1];
  if (song1 === undefined) throw new Error('expected at least 2 corpus songs');
  const endQuanta = Math.ceil((song1.durationSeconds * SAMPLE_RATE) / QUANTUM_FRAMES) + 12;
  const steps: ParityStep[] = [
    { kind: 'pause' },
    { kind: 'seekTime', seconds: 0.25 },
    { kind: 'render', quanta: 4 },
    { kind: 'stereoSeparation', percent: 60 },
    { kind: 'interpolation', mode: 'cubic' },
    { kind: 'modFilter', model: 'a500' },
    { kind: 'load', id: 1, songIndex: 0, mode: 'pass' },
    { kind: 'render', quanta: 3 },
    { kind: 'play' },
    { kind: 'render', quanta: 12 },
    { kind: 'mute', channel: 0, muted: true },
    { kind: 'render', quanta: 8 },
    { kind: 'seekTime', seconds: 2879.6 / SAMPLE_RATE },
    { kind: 'pause' },
    { kind: 'seek', order: 0, row: 1 },
    { kind: 'seekTime', seconds: 0.05 },
    { kind: 'mode', mode: 'loop' },
    { kind: 'stereoSeparation', percent: 140 },
    { kind: 'interpolation', mode: 'none' },
    { kind: 'modFilter', model: 'a1200' },
    { kind: 'play' },
    { kind: 'render', quanta: 10 },
    { kind: 'load', id: 2, songIndex: 1, mode: 'pass' },
    { kind: 'play' },
    { kind: 'render', quanta: endQuanta },
    { kind: 'render', quanta: 6 },
    { kind: 'load', id: 3, songIndex: CORRUPT_UNKNOWN_INDEX, mode: 'pass' },
    { kind: 'render', quanta: 2 },
    { kind: 'load', id: 4, songIndex: CORRUPT_TRUNCATED_XM_INDEX, mode: 'pass' },
    { kind: 'load', id: 5, songIndex: 2, mode: 'pass' },
    { kind: 'play' },
    { kind: 'render', quanta: 10 },
  ];
  if (songs.length >= 4) {
    steps.push(
      { kind: 'load', id: 6, songIndex: 3, mode: 'loop' },
      { kind: 'play' },
      { kind: 'render', quanta: 10 },
    );
  }
  steps.push(
    { kind: 'load', id: 7, songIndex: multiSongIndex, mode: 'pass', song: 1 },
    { kind: 'play' },
    { kind: 'render', quanta: 10 },
    { kind: 'load', id: 8, songIndex: multiSongIndex, mode: 'loop', song: 99 },
    { kind: 'play' },
    { kind: 'render', quanta: 6 },
    { kind: 'load', id: 9, songIndex: 0, mode: 'pass', playAs: 'openmpt' },
    { kind: 'play' },
    { kind: 'render', quanta: 10 },
  );
  steps.push({ kind: 'pause' }, { kind: 'unload' });
  return steps;
}

function withMultiSongEntry(songs: readonly SelectedCorpusSong[]): {
  readonly songs: readonly SelectedCorpusSong[];
  readonly multiSongIndex: number;
} {
  const host = getShippedHost();
  for (const entry of CORPUS) {
    const bytes = entry.bytes();
    const opened = host.openSong(bytes);
    if (!opened.ok) continue;
    const song = opened.value;
    try {
      if (song.songCount() < 2) continue;
      const known = songs.findIndex((chosen) => chosen.id === entry.id);
      if (known >= 0) return { songs, multiSongIndex: known };
      const facts = song.facts();
      const added: SelectedCorpusSong = {
        id: entry.id,
        format: entry.format,
        fileName: entry.fileName,
        channels: facts.module.channels,
        orders: facts.module.orders.length,
        durationSeconds: song.measure(SAMPLE_RATE, 'none').seconds,
        bytes,
      };
      return { songs: [...songs, added], multiSongIndex: songs.length };
    } finally {
      song.free();
    }
  }
  throw new Error('worklet-parity-oracle: no corpus file holds more than one song');
}

function buildDelayedLoadSteps(): readonly ParityStep[] {
  return [
    { kind: 'load', id: 101, songIndex: 0, mode: 'pass' },
    { kind: 'play' },
    { kind: 'render', quanta: DELAYED_LOAD_PRE_QUANTA },
    { kind: 'load', id: 102, songIndex: 1, mode: 'pass' },
    { kind: 'stereoSeparation', percent: 60 },
    { kind: 'interpolation', mode: 'cubic' },
    { kind: 'modFilter', model: 'a500' },
    { kind: 'mute', channel: 0, muted: true },
    { kind: 'seekTime', seconds: 0.04 },
    { kind: 'play' },
    { kind: 'render', quanta: 18 },
    { kind: 'pause' },
    { kind: 'unload' },
  ];
}

function makeRng(initialSeed: number): () => number {
  let state = initialSeed >>> 0;
  if (state === 0) state = 1;
  return (): number => {
    state ^= (state << 13) >>> 0;
    state ^= state >>> 17;
    state ^= (state << 5) >>> 0;
    return state >>> 0;
  };
}

function buildSeededWalkSteps(
  walkIndex: number,
  songs: readonly SelectedCorpusSong[],
  nextU32: () => number,
): readonly ParityStep[] {
  const steps: ParityStep[] = [];
  let nextLoadId = walkIndex * 1000 + 1;
  const stereoChoices = [0, 40, 60, 100, 150, 200, -15, 260] as const;
  const stepCount = 34 + (nextU32() % 14);

  const firstSong = nextU32() % songs.length;
  steps.push({
    kind: 'load',
    id: nextLoadId++,
    songIndex: firstSong,
    mode: nextU32() % 2 === 0 ? 'pass' : 'loop',
  });
  let currentSongIdx = firstSong;

  for (let i = 0; i < stepCount; i++) {
    const roll = nextU32() % 100;
    if (roll < 14) {
      const corruptRoll = nextU32() % 8;
      let songIndex: number;
      if (corruptRoll === 0) {
        songIndex = CORRUPT_UNKNOWN_INDEX;
      } else if (corruptRoll === 1) {
        songIndex = CORRUPT_TRUNCATED_XM_INDEX;
      } else {
        songIndex = nextU32() % songs.length;
        currentSongIdx = songIndex;
      }
      steps.push({
        kind: 'load',
        id: nextLoadId++,
        songIndex,
        mode: nextU32() % 3 === 0 ? 'loop' : 'pass',
        song: nextU32() % 4 === 0 ? 1 : 0,
        playAs: PLAY_AS_MODES[nextU32() % PLAY_AS_MODES.length] ?? 'tracker',
      });
    } else if (roll < 19) {
      steps.push({ kind: 'unload' });
    } else if (roll < 33) {
      steps.push({ kind: 'play' });
    } else if (roll < 43) {
      steps.push({ kind: 'pause' });
    } else if (roll < 52) {
      const song = songs[currentSongIdx];
      const maxOrders = song === undefined ? 1 : Math.max(1, song.orders);
      steps.push({
        kind: 'seek',
        order: nextU32() % (maxOrders + 1),
        row: nextU32() % 20,
      });
    } else if (roll < 62) {
      const song = songs[currentSongIdx];
      const dur = song === undefined ? 0.5 : song.durationSeconds;
      const boundary = nextU32() % 5 === 0 ? 2879.6 / SAMPLE_RATE : ((nextU32() % 120) / 100) * dur;
      steps.push({ kind: 'seekTime', seconds: boundary });
    } else if (roll < 69) {
      const song = songs[currentSongIdx];
      const chLimit = song === undefined ? 4 : Math.max(1, song.channels);
      steps.push({
        kind: 'mute',
        channel: nextU32() % chLimit,
        muted: nextU32() % 2 === 0,
      });
    } else if (roll < 75) {
      steps.push({ kind: 'mode', mode: nextU32() % 2 === 0 ? 'pass' : 'loop' });
    } else if (roll < 82) {
      const percent = stereoChoices[nextU32() % stereoChoices.length] ?? 100;
      steps.push({ kind: 'stereoSeparation', percent });
    } else if (roll < 84) {
      const mode = INTERPOLATION_MODES[nextU32() % INTERPOLATION_MODES.length] ?? 'linear';
      steps.push({ kind: 'interpolation', mode });
    } else if (roll < 86) {
      const model = MOD_FILTERS[nextU32() % MOD_FILTERS.length] ?? 'off';
      steps.push({ kind: 'modFilter', model });
    } else {
      const quanta = nextU32() % 10 === 0 ? 28 + (nextU32() % 36) : 1 + (nextU32() % 14);
      steps.push({ kind: 'render', quanta });
    }
  }

  steps.push({ kind: 'render', quanta: 2 }, { kind: 'pause' }, { kind: 'unload' });
  return steps;
}

export interface GenerateWorkletParityOracleOptions {
  readonly repoRoot: string;
  readonly outPath: string;
  readonly seededWalkCount: number;
}

export async function generateWorkletParityOracle(
  options: GenerateWorkletParityOracleOptions,
): Promise<WorkletParityOracleDocument> {
  const { repoRoot, outPath, seededWalkCount } = options;
  const corpusDir = join(repoRoot, 'target/corpus');
  writeCorpus(corpusDir);

  const shippedWasmRel = 'target/wasm-shipped/lighttracker_wasm_bg.wasm';
  if (!existsSync(join(repoRoot, shippedWasmRel))) {
    throw new Error(
      `worklet-parity-oracle: missing shipped WASM build at '${shippedWasmRel}' (run scripts/build-wasm-shipped.ts first)`,
    );
  }
  const engineModule = new WebAssembly.Module(readFileSync(join(repoRoot, shippedWasmRel)));

  const ProcessorCtor = await loadWorkletProcessorCtor();

  const { songs: chosenSongs, multiSongIndex } = withMultiSongEntry(selectCorpusSongs());
  const delayedLeadSong = chosenSongs[0];
  if (delayedLeadSong === undefined) {
    throw new Error('worklet-parity-oracle: missing delayedLoad lead song at index 0');
  }
  verifyDelayedLoadSongAudible(ProcessorCtor, engineModule, delayedLeadSong);
  const scripted = runScenarioOnProcessor(
    ProcessorCtor,
    engineModule,
    chosenSongs,
    'scripted',
    buildScriptedSteps(chosenSongs, multiSongIndex),
  );
  const delayedLoad = runScenarioOnProcessor(
    ProcessorCtor,
    engineModule,
    chosenSongs,
    'delayedLoad',
    buildDelayedLoadSteps(),
  );
  const rng = makeRng(WALK_SEED);
  const seededWalks: SerializedScenario[] = [];
  for (let i = 0; i < seededWalkCount; i++) {
    seededWalks.push(
      runScenarioOnProcessor(
        ProcessorCtor,
        engineModule,
        chosenSongs,
        `seeded-walk-${String(i + 1).padStart(2, '0')}`,
        buildSeededWalkSteps(i + 1, chosenSongs, rng),
      ),
    );
  }
  const songs = chosenSongs;

  if (shippedHostLiveSessions() !== 0) {
    throw new Error(
      `worklet-parity-oracle: leaked ${shippedHostLiveSessions()} live engine session(s)`,
    );
  }

  const hashedRelPaths = collectTransitiveDependencies(repoRoot, [
    'package.json',
    'test/support/worklet-parity-oracle.ts',
    'web/src/scripts/worklet.ts',
    'web/src/lib/wasm-host.ts',
    shippedWasmRel,
  ]);
  const fileHashes: OracleFileHash[] = hashedRelPaths.map((relPath) => ({
    path: posix.normalize(relPath),
    sha256: sha256File(join(repoRoot, relPath)),
  }));

  const doc: WorkletParityOracleDocument = {
    schemaVersion: 1,
    sampleRate: SAMPLE_RATE,
    quantumFrames: QUANTUM_FRAMES,
    walkSeed: WALK_SEED,
    fileHashes,
    corpusSongs: songs.map((song) => ({
      id: song.id,
      format: song.format,
      fileName: song.fileName,
      sha256: createHash('sha256').update(song.bytes).digest('hex'),
      channels: song.channels,
      orders: song.orders,
      durationSeconds: song.durationSeconds,
    })),
    corruptUnknownBytes: [...CORRUPT_UNKNOWN_BYTES],
    corruptTruncatedXmBytes: [...CORRUPT_TRUNCATED_XM_BYTES],
    scripted,
    delayedLoad,
    seededWalks,
  };

  mkdirSync(dirname(outPath), { recursive: true });
  writeFileSync(outPath, `${JSON.stringify(doc, null, 2)}\n`, 'utf8');
  return doc;
}

const THIS_FILE = resolve(fileURLToPath(import.meta.url));
if (import.meta.main) {
  const repoRoot = join(dirname(THIS_FILE), '../..');
  let outPath = join(repoRoot, 'target/worklet-parity/oracle.json');
  let seededWalkCount = DEFAULT_SEEDED_WALK_COUNT;
  for (let i = 2; i < process.argv.length; i++) {
    const arg = process.argv[i];
    const next = process.argv[i + 1];
    if (arg === '--out' && next !== undefined) {
      outPath = resolve(repoRoot, next);
      i++;
    } else if (arg === '--walks' && next !== undefined) {
      const parsed = Number.parseInt(next, 10);
      if (!Number.isInteger(parsed) || parsed < 1) {
        throw new Error(`invalid --walks value '${next}'`);
      }
      seededWalkCount = parsed;
      i++;
    }
  }
  const doc = await generateWorkletParityOracle({ repoRoot, outPath, seededWalkCount });
  process.stderr.write(
    `worklet-parity-oracle: wrote ${doc.corpusSongs.length} corpus songs, ${doc.fileHashes.length} hashed files, scripted(${doc.scripted.reports.length} reports), delayedLoad(${doc.delayedLoad.reports.length} reports), and ${doc.seededWalks.length} seeded walks to ${toPosixRelative(repoRoot, outPath)}\n`,
  );
}
