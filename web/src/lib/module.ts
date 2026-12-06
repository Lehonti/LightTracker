// Plain structured-cloneable module model projected from WASM (wasm-wire.ts).

/** Ordered by WASM wire tag (0..8); see READ_FORMATS for signature-detection order. */
export const MODULE_FORMATS = ['xm', 's3m', 'mtm', '669', 'stm', 'ult', 'far', 'mod', 'it'] as const;
export type ModuleFormat = (typeof MODULE_FORMATS)[number];

type FrequencyModel = 'linear' | 'period' | 'hertz' | 'proTracker';

type PeriodLimits =
  | 'fastTracker'
  | 'screamTracker'
  | 'modRange'
  | 'least64'
  | 'composer669'
  | 'farandole'
  | 'openmptMod'
  | 'impulseTracker';

/** Per-format engine behavior flags decoded from WASM; authoritative semantics live in crates/lighttracker-engine. */
export interface PlaybackRules {
  readonly commands: 'draft' | 'fastTracker' | 'extended';
  readonly periods: FrequencyModel;
  readonly periodLimits: PeriodLimits;
  readonly effectMemory: 'perEffect' | 'shared' | 'none';
  readonly volumeSlides: 'laterTicks' | 'everyTick';
  readonly firstTickWaves: 'advance' | 'hold' | 'skip';
  readonly tremoloDepth: 'full' | 'half';
  readonly panLaw: 'equalPower' | 'ft2' | 'linear';
  readonly tickFrames: 'carried' | 'truncated';
  readonly tempoFrom: 'firstTick' | 'secondTick';
  readonly retrigger: 'laterTicks' | 'withoutNote' | 'farandole';
  readonly delayedSample: 'withNote' | 'firstTick';
  readonly sampleVolume: 'everyNote' | 'withInstrument' | 'swapsSample' | 'swapsAtLoopEnd' | 'swapsPlayingAtLoopEnd';
  readonly offsetPastLoop: 'plays' | 'stops' | 'wraps' | 'restartsLoop';
  readonly gainRamp: 'wholeTick' | 'byChange' | 'quickSlides';
  readonly tremorCount: 'modulo' | 'wraps';
  readonly glissando: 'ignored' | 'laterTicks' | 'whileSliding' | 'fastTracker';
  readonly noteOffset: 'own' | 'stacked';
  readonly middleCNotes: 'model' | 'wholeHertz';
  readonly relativeNotes: 'exact' | 'fastTrackerTable' | 'fastTrackerSixteenths' | 'fastTrackerTableClamped';
  readonly tonePortaOnStopped: 'slidesSilent' | 'restartsSample' | 'startsOnUntouched';
  readonly sampleFinetune: 'allBits' | 'fastTracker';
  readonly sampleLoops: 'plain' | 'invertible' | 'proTracker';
  readonly arpeggio: 'rowTicks' | 'fastTracker' | 'fromChannelNote';
  readonly extendedPan: 'byCommands' | 's3m15';
  readonly randomWave: 'byCommands' | 'table';
  readonly patternDelayRepeats: 'byFirstTickWaves' | 'holdFirstTick';
  readonly channelFinetune: 'bySampleVolume' | 'sticky';
  readonly setFinetune: 'nextNote' | 'retunesPlaying';
  readonly missingPattern: 'blank' | 'skip';
  readonly sampleEndDecay: 'stop' | 'offsetDecay';
  readonly modFilterRule: 'byFormat' | 'off';
  readonly impulseFilter: 'impulseTracker' | 'modPlug' | 'modPlugExtended';
  readonly impulseExtensions: 'impulseTracker' | 'openmpt';
}

export type OneOrMore<T> = readonly [T, ...T[]];

/** Closed value lists in WASM wire tag order (must match crates/lighttracker-wasm). */
export const RULE_VALUES: { readonly [Rule in keyof PlaybackRules]: OneOrMore<PlaybackRules[Rule]> } = {
  commands: ['draft', 'fastTracker', 'extended'],
  periods: ['linear', 'period', 'hertz', 'proTracker'],
  periodLimits: ['fastTracker', 'screamTracker', 'modRange', 'least64', 'composer669', 'farandole', 'openmptMod', 'impulseTracker'],
  effectMemory: ['perEffect', 'shared', 'none'],
  volumeSlides: ['laterTicks', 'everyTick'],
  firstTickWaves: ['advance', 'hold', 'skip'],
  tremoloDepth: ['full', 'half'],
  panLaw: ['equalPower', 'ft2', 'linear'],
  tickFrames: ['carried', 'truncated'],
  tempoFrom: ['firstTick', 'secondTick'],
  retrigger: ['laterTicks', 'withoutNote', 'farandole'],
  delayedSample: ['withNote', 'firstTick'],
  sampleVolume: ['everyNote', 'withInstrument', 'swapsSample', 'swapsAtLoopEnd', 'swapsPlayingAtLoopEnd'],
  offsetPastLoop: ['plays', 'stops', 'wraps', 'restartsLoop'],
  gainRamp: ['wholeTick', 'byChange', 'quickSlides'],
  tremorCount: ['modulo', 'wraps'],
  glissando: ['ignored', 'laterTicks', 'whileSliding', 'fastTracker'],
  noteOffset: ['own', 'stacked'],
  middleCNotes: ['model', 'wholeHertz'],
  relativeNotes: ['exact', 'fastTrackerTable', 'fastTrackerSixteenths', 'fastTrackerTableClamped'],
  tonePortaOnStopped: ['slidesSilent', 'restartsSample', 'startsOnUntouched'],
  sampleFinetune: ['allBits', 'fastTracker'],
  sampleLoops: ['plain', 'invertible', 'proTracker'],
  arpeggio: ['rowTicks', 'fastTracker', 'fromChannelNote'],
  extendedPan: ['byCommands', 's3m15'],
  randomWave: ['byCommands', 'table'],
  patternDelayRepeats: ['byFirstTickWaves', 'holdFirstTick'],
  channelFinetune: ['bySampleVolume', 'sticky'],
  setFinetune: ['nextNote', 'retunesPlaying'],
  missingPattern: ['blank', 'skip'],
  sampleEndDecay: ['stop', 'offsetDecay'],
  modFilterRule: ['byFormat', 'off'],
  impulseFilter: ['impulseTracker', 'modPlug', 'modPlugExtended'],
  impulseExtensions: ['impulseTracker', 'openmpt'],
};

export type SampleLoop =
  | { readonly kind: 'none' }
  | { readonly kind: 'forward' | 'pingpong'; readonly start: number; readonly length: number };

/** True iff loop is non-none with finite start >= 0, length > 0, and finite end. */
export function hasActiveLoop(
  loop: SampleLoop,
): loop is { readonly kind: 'forward' | 'pingpong'; readonly start: number; readonly length: number } {
  return (
    loop.kind !== 'none' &&
    Number.isFinite(loop.start) &&
    loop.start >= 0 &&
    Number.isFinite(loop.length) &&
    loop.length > 0 &&
    Number.isFinite(loop.start + loop.length)
  );
}

/** 'relative': semitones + finetune (-128..127 in 1/128 semitone); 'middleC': C-4 rate in Hz. */
export type Tuning =
  | { readonly kind: 'relative'; readonly relativeNote: number; readonly finetune: number }
  | { readonly kind: 'middleC'; readonly rate: number };

export interface Sample {
  readonly name: string;
  /** Mono or left-channel frames in [-1, 1). */
  readonly data: Float32Array;
  /** Right-channel frames in [-1, 1) for stereo samples; omitted when mono. */
  readonly rightData?: Float32Array;
  /** 11-byte OPL2 register patch for AdLib instruments; omitted for PCM. */
  readonly opl?: Uint8Array;
  readonly loop: SampleLoop;
  /** 0..64. */
  readonly volume: number;
  /** 0..255 (128 = center); undefined if sample has no default pan. */
  readonly panning: number | undefined;
  readonly tuning: Tuning;
}

/** Points are [tick, value] with value in 0..64. */
export interface Envelope {
  readonly points: OneOrMore<readonly [number, number]>;
  readonly sustainPoint: number | undefined;
  readonly loopStart: number | undefined;
  readonly loopEnd: number | undefined;
}

const VIBRATO_TYPE = { sine: 0, square: 1, rampDown: 2, rampUp: 3, random: 4 } as const;
export type VibratoType = (typeof VIBRATO_TYPE)[keyof typeof VIBRATO_TYPE];

export interface Instrument {
  readonly name: string;
  readonly samples: readonly Sample[];
  /** 96-entry map from note index (0..95) to sample index. */
  readonly keymap: Uint8Array;
  readonly volumeEnvelope: Envelope | undefined;
  readonly panningEnvelope: Envelope | undefined;
  readonly vibratoType: VibratoType;
  readonly vibratoSweep: number;
  readonly vibratoDepth: number;
  readonly vibratoRate: number;
  /** Subtracted from fade level (32768) per tick after key-off. */
  readonly fadeout: number;
}

/** Row-major cells: CELL_BYTES (5) bytes per channel per row. */
export interface Pattern {
  readonly rows: number;
  readonly cells: Uint8Array;
}

export const CELL_BYTES = 5;

export const CELL_FIELD = { note: 0, instrument: 1, volume: 2, effect: 3, parameter: 4 } as const;

/** Playable notes are 1..96 (C-0..B-7); 0 = empty, 97 = key-off. */
export const LAST_NOTE = 96;
/** Note byte for key-off / note-cut. */
export const KEY_OFF_NOTE = 97;

const MISSING_PATTERN_ROWS = 64;

/** Tick duration in seconds = TICK_SECONDS_AT_ONE_BPM / bpm (20 ms at 125 BPM). */
export const TICK_SECONDS_AT_ONE_BPM = 2.5;

export const MODULE_MAX_BYTES = 64 * 1024 * 1024;

/** Post-end-code order-list entries retained for multi-song discovery without altering song 0's orders. */
export interface ExtraOrders {
  /** Pattern numbers for unified orders starting at module.orders.length. */
  readonly orders: readonly number[];
  /** Sequential successor per unified order; totalOrders(module) marks end-of-sequence. */
  readonly nextOrder: readonly number[];
  /** File order -> unified order map; totalOrders(module) leaves the list. */
  readonly jumpTargets: readonly number[];
  /** Unified order indices in original file-table order. */
  readonly fileScanOrder: readonly number[];
}

/** value is 0..127, or undefined to use the Zxx parameter. */
export interface FilterMacro {
  readonly target: 'cutoff' | 'resonance';
  readonly value: number | undefined;
}

// globalVolume/mixVolume/separation: 0..128; channels[64]: pan 0..64 or 100 (surround), volume 0..64; macros: SF0..SFF (16) and Z80..ZFF (128).
interface ImpulseSong {
  readonly flags: {
    readonly stereo: boolean;
    readonly linearSlides: boolean;
    readonly oldEffects: boolean;
    readonly compatibleGxx: boolean;
  };
  readonly macros: { readonly parametered: readonly (FilterMacro | undefined)[]; readonly fixed: readonly (FilterMacro | undefined)[] };
  readonly globalVolume: number;
  readonly mixVolume: number;
  readonly separation: number;
  readonly channels: readonly { readonly pan: number; readonly volume: number; readonly enabled: boolean }[];
}

export interface ImpulseSample {
  /** 0..64. */
  readonly globalVolume: number;
  /** 0..64 or 100 (surround); undefined uses channel pan. */
  readonly pan: number | undefined;
  readonly sustainLoop: SampleLoop;
  readonly autoVibrato: {
    readonly wave: 'sine' | 'rampDown' | 'square' | 'random' | 'rampUp';
    readonly speed: number;
    readonly depth: number;
    readonly rate: number;
  };
}

/** Up to 25 [tick, value] nodes (value 0..64, non-decreasing ticks). */
export interface ImpulseEnvelope {
  readonly nodes: OneOrMore<readonly [number, number]>;
  readonly enabled: boolean;
  readonly loop: readonly [number, number] | undefined;
  readonly sustain: readonly [number, number] | undefined;
  readonly carry: boolean;
}

export interface ImpulseInstrument {
  readonly name: string;
  readonly newNoteAction: 'cut' | 'continue' | 'noteOff' | 'noteFade';
  readonly duplicateCheck: 'off' | 'note' | 'sample' | 'instrument';
  readonly duplicateAction: 'cut' | 'noteOff' | 'noteFade';
  /** 0..1024 per tick (from 1024). */
  readonly fadeout: number;
  /** -32..32 eighths of a pan step per semitone from pitchPanCenter (0..119). */
  readonly pitchPanSeparation: number;
  readonly pitchPanCenter: number;
  /** 0..128. */
  readonly globalVolume: number;
  /** 0..64 or 100 (surround); undefined uses channel pan. */
  readonly pan: number | undefined;
  /** 0..100%. */
  readonly volumeSwing: number;
  /** 0..64 pan steps. */
  readonly panSwing: number;
  /** 0..127. */
  readonly filterCutoff: number | undefined;
  /** 0..127. */
  readonly filterResonance: number | undefined;
  /** 240 bytes: 120 pairs of [note, 1-based sample (0 = none)]. */
  readonly keyboard: Uint8Array;
  readonly volumeEnvelope: ImpulseEnvelope | undefined;
  readonly panEnvelope: ImpulseEnvelope | undefined;
  readonly pitchEnvelope: ImpulseEnvelope | undefined;
  readonly pitchEnvelopeTarget: 'pitch' | 'filterCutoff';
}

export interface ImpulseParts {
  readonly song: ImpulseSong;
  readonly samples: readonly ImpulseSample[];
  /** Defined in instrument mode (sparse slots); undefined in sample mode. */
  readonly instruments: readonly (ImpulseInstrument | undefined)[] | undefined;
}

export interface Module {
  readonly format: ModuleFormat;
  readonly rules: PlaybackRules;
  readonly title: string;
  readonly tracker: string;
  readonly channels: number;
  /** Initial channel pans (0..255, 128 center); undefined for XM default LRRL. */
  readonly channelPans: readonly number[] | undefined;
  /** Non-empty list of playable song-0 pattern numbers (0-based order indices). */
  readonly orders: readonly number[];
  /** Ascending order indices followed by an end code in the file (never the last order). */
  readonly sequenceEnds: readonly number[];
  /** File order -> unified order map for Bxx (orders.length leaves list); undefined when identity. */
  readonly jumpTargets: readonly number[] | undefined;
  readonly restartOrder: number;
  readonly patterns: readonly Pattern[];
  readonly instruments: readonly Instrument[];
  /** Ticks per row (1..255). */
  readonly defaultSpeed: number;
  /** BPM (32..255, or fractional for STM). */
  readonly defaultTempo: number;
  /** 0..64. */
  readonly globalVolume: number;
  /** Mix gain multiplier (1 = FT2 baseline). */
  readonly amplification: number;
  readonly message?: readonly string[];
  readonly extraOrders?: ExtraOrders;
  readonly impulse?: ImpulseParts;
}

/** Pattern row count for unified order, or 64 if missing. */
export function rowsOf(module: Module, order: number): number {
  return module.patterns[patternAt(module, order) ?? -1]?.rows ?? MISSING_PATTERN_ROWS;
}

/** Total unified orders (song 0 + extraOrders). */
export function totalOrders(module: Module): number {
  return module.orders.length + (module.extraOrders?.orders.length ?? 0);
}

/** Pattern index for unified order, or undefined if out of range. */
export function patternAt(module: Module, order: number): number | undefined {
  return order < module.orders.length ? module.orders[order] : module.extraOrders?.orders[order - module.orders.length];
}

/** Sequential successor of unified order, or totalOrders(module) when leaving the list. */
export function nextOrder(module: Module, order: number): number {
  const extra = module.extraOrders;
  if (extra !== undefined) return extra.nextOrder[order] ?? totalOrders(module);
  return order + 1 >= module.orders.length || module.sequenceEnds.includes(order) ? module.orders.length : order + 1;
}

/** Trimmed title, or fallback if blank. */
export function songTitle(title: string, fallback: string): string {
  const trimmed = title.trim();
  return trimmed === '' ? fallback : trimmed;
}

export type InstrumentPart = `instrument ${number}`;
export type SamplePart = `${InstrumentPart} sample ${number}`;
export type PatternPart = `pattern ${number}`;
type TrackPart = `track ${number}`;
/** Patterns are 0-based; instruments, samples, and tracks are 1-based. */
export type FilePart = 'the header' | 'the order table' | PatternPart | InstrumentPart | SamplePart | TrackPart;

export type EnvelopeName = 'volume' | 'panning' | 'pitch';

export type LoopName = 'loop' | 'sustain';

export type ImpulseField =
  | 'songGlobalVolume'
  | 'mixVolume'
  | 'separation'
  | 'sampleGlobalVolume'
  | 'instrumentGlobalVolume'
  | 'fadeout'
  | 'pitchPanSeparation'
  | 'pitchPanCenter'
  | 'volumeSwing'
  | 'panSwing'
  | 'filterCutoff'
  | 'filterResonance';

/** Non-fatal parse repairs and unplayed features; numeric values use raw file units. */
export type ParseWarning =
  | { readonly kind: 'truncated'; readonly what: FilePart }
  | { readonly kind: 'shortHeader'; readonly what: FilePart; readonly bytes: number }
  | { readonly kind: 'orderOutOfRange'; readonly order: number; readonly pattern: number }
  | { readonly kind: 'restartOutOfRange'; readonly restartOrder: number }
  | { readonly kind: 'speedOutOfRange'; readonly speed: number }
  | { readonly kind: 'tempoOutOfRange'; readonly tempo: number }
  | { readonly kind: 'globalVolumeOutOfRange'; readonly globalVolume: number }
  | { readonly kind: 'keymapOutOfRange'; readonly what: InstrumentPart; readonly notes: number }
  | { readonly kind: 'vibratoTypeOutOfRange'; readonly what: InstrumentPart; readonly vibratoType: number }
  | {
      readonly kind: 'envelopePointsOutOfRange';
      readonly what: InstrumentPart;
      readonly envelope: EnvelopeName;
      readonly points: number;
      readonly kept: number;
    }
  | { readonly kind: 'envelopeValueOutOfRange'; readonly what: InstrumentPart; readonly envelope: EnvelopeName; readonly points: number }
  | { readonly kind: 'envelopeSustainOutOfRange'; readonly what: InstrumentPart; readonly envelope: EnvelopeName; readonly sustainPoint: number }
  | {
      readonly kind: 'envelopeLoopOutOfRange';
      readonly what: InstrumentPart;
      readonly envelope: EnvelopeName;
      readonly loopName: LoopName;
      readonly loopStart: number;
      readonly loopEnd: number;
    }
  | { readonly kind: 'sampleVolumeOutOfRange'; readonly what: SamplePart; readonly volume: number }
  | {
      readonly kind: 'sampleLoopOutOfRange';
      readonly what: SamplePart;
      readonly loopName: LoopName;
      readonly loopStart: number;
      readonly loopLength: number;
    }
  | { readonly kind: 'sampleRateOutOfRange'; readonly what: SamplePart; readonly rate: number }
  | { readonly kind: 'samplePacked'; readonly what: SamplePart }
  | { readonly kind: 'oplSilent'; readonly what: InstrumentPart }
  | { readonly kind: 'noteOutOfRange'; readonly what: PatternPart; readonly cells: number }
  | { readonly kind: 'notePastModRange'; readonly what: PatternPart; readonly cells: number }
  | { readonly kind: 'volumeOutOfRange'; readonly what: PatternPart; readonly cells: number }
  | { readonly kind: 'effectNotPlayed'; readonly what: PatternPart; readonly cells: number }
  | { readonly kind: 'volumeNotPlayed'; readonly what: PatternPart; readonly cells: number }
  | {
      readonly kind: 'impulseValueOutOfRange';
      readonly what: FilePart;
      readonly field: ImpulseField;
      readonly value: number;
      readonly played: number;
    }
  | { readonly kind: 'envelopeLoopCut'; readonly what: InstrumentPart; readonly envelope: EnvelopeName; readonly loopName: LoopName }
  | { readonly kind: 'sampleCountOutOfRange'; readonly samples: number }
  | { readonly kind: 'patternRowsOutOfRange'; readonly what: PatternPart; readonly rows: number }
  | { readonly kind: 'patternRowLeftOut'; readonly what: PatternPart }
  | { readonly kind: 'cellsPastLastChannel'; readonly what: PatternPart; readonly cells: number };

export interface Parsed {
  readonly module: Module;
  readonly warnings: readonly ParseWarning[];
}

/** Reference C-4 rate in Hz across Amiga, S3M, and hertz models. */
export const MIDDLE_C_RATE = 8363;

/** C-4 pitch in Hz for OPL2 voices. */
export const OPL_MIDDLE_C_HZ = 261.6255653;

/** 2x each 4-bit OPL2 frequency multiplier (0.5..15) for integer math. */
export const OPL_MULT2 = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 20, 24, 24, 30, 30] as const;

/** Sample at step (0..1023) of YMF262 waveform (0..7). */
export function oplWaveStep(waveform: number, step: number): number {
  const i = step & 1023;
  const theta = ((i + 0.5) * 2 * Math.PI) / 1024;
  switch (waveform & 7) {
    case 0:
      return Math.sin(theta);
    case 1:
      return i < 512 ? Math.sin(theta) : 0;
    case 2:
      return Math.abs(Math.sin(theta));
    case 3:
      return (i & 256) === 0 ? Math.abs(Math.sin(theta)) : 0;
    case 4:
      return i < 512 ? Math.sin(theta * 2) : 0;
    case 5:
      return i < 512 ? Math.abs(Math.sin(theta * 2)) : 0;
    case 6:
      return i < 512 ? 1 : -1;
    case 7:
      return i < 512 ? Math.pow(2, -i / 64) : -Math.pow(2, -(1023 - i) / 64);
    default:
      return 0;
  }
}

export type XmField =
  | 'header size'
  | 'channels'
  | 'song length'
  | 'patterns'
  | 'instruments'
  | `pattern ${number} header size`
  | `pattern ${number} rows`
  | `${InstrumentPart} header size`
  | `${InstrumentPart} samples`;

export type S3mField = 'file type' | 'sample format' | 'orders' | 'instruments';

export type MtmField = 'version' | 'orders' | 'rows' | 'channels';

export type StmField = 'version' | 'patterns' | 'global volume' | 'instruments' | 'orders';

export type UltField = 'version' | 'orders' | 'channels';

export type Six69Field = 'sample length' | 'orders';

export type FarField = 'file type' | 'header length' | 'orders';

export type ModField = 'orders' | 'samples';

export type ItField = 'instruments' | 'samples' | 'orders';

type FormatRefusal<Field> =
  | { readonly kind: 'invalidHeader'; readonly field: Field }
  | { readonly kind: 'truncated'; readonly what: FilePart };

export type XmRefusal =
  | { readonly kind: 'oldVersion'; readonly version: number }
  | FormatRefusal<XmField>;

export type ModuleError =
  | { readonly kind: 'tooLarge'; readonly bytes: number }
  | { readonly kind: 'unknownFormat' }
  | { readonly kind: 'refused'; readonly format: 'xm'; readonly reason: XmRefusal }
  | { readonly kind: 'refused'; readonly format: 's3m'; readonly reason: FormatRefusal<S3mField> }
  | { readonly kind: 'refused'; readonly format: 'mtm'; readonly reason: FormatRefusal<MtmField> }
  | { readonly kind: 'refused'; readonly format: 'stm'; readonly reason: FormatRefusal<StmField> }
  | { readonly kind: 'refused'; readonly format: 'ult'; readonly reason: FormatRefusal<UltField> }
  | { readonly kind: 'refused'; readonly format: 'far'; readonly reason: FormatRefusal<FarField> }
  | { readonly kind: 'refused'; readonly format: 'mod'; readonly reason: FormatRefusal<ModField> }
  | { readonly kind: 'refused'; readonly format: '669'; readonly reason: FormatRefusal<Six69Field> }
  | { readonly kind: 'refused'; readonly format: 'it'; readonly reason: FormatRefusal<ItField> };

export interface SongTimeline {
  readonly seconds: number;
  /** Start time in seconds for each order, or undefined if never reached. */
  readonly orderStarts: readonly (number | undefined)[];
}

/** First order reached at 0 s, or 0 if none. */
export function firstOrderOf(timeline: SongTimeline): number {
  return Math.max(timeline.orderStarts.indexOf(0), 0);
}

/** Ascending orders for subsong: all song-0 orders for subsong 0, reached orders for later subsongs. */
export function songOrders(module: Module, timeline: SongTimeline, subsong: number): readonly number[] {
  if (subsong === 0) return module.orders.map((_, order) => order);
  return timeline.orderStarts.flatMap((start, order) => (start === undefined ? [] : [order]));
}

/** Index in ascending orders of the last entry <= order, or 0. */
export function orderIndex(orders: readonly number[], order: number): number {
  let at = 0;
  for (const [index, listed] of orders.entries()) if (listed <= order) at = index;
  return at;
}

/** Adjacent entry in orders relative to orderIndex, or undefined at ends. */
export function orderStep(orders: readonly number[], order: number, step: -1 | 1): number | undefined {
  return orders[orderIndex(orders, order) + step];
}

export interface CellWords {
  /** 256 three-char note strings indexed by raw byte 0..255. */
  readonly notes: readonly string[];
  /** 256 instrument strings indexed by raw byte 0..255. */
  readonly instruments: readonly string[];
  /** 256 volume strings indexed by raw byte 0..255 (2 chars; 3 for IT). */
  readonly volumes: readonly string[];
  /** Sorted distinct (effect << 8) | parameter keys (includes 0). */
  readonly effectKeys: Uint16Array;
  /** Parallel 3-char strings for effectKeys. */
  readonly effectWords: readonly string[];
}
