// Structured-cloneable AudioWorklet protocol; every FromEngine report echoes its load id.
import type { ModuleError } from '../module.ts';

export const PROCESSOR_NAME = 'lighttracker';

/** Percent bounds; 100 (neutral) is a no-op pass-through. */
export const STEREO_SEPARATION = { least: 0, neutral: 100, most: 200 } as const;

/** Clamps to 0..200; throws RangeError on NaN. */
export function clampStereoSeparation(percent: number): number {
  if (Number.isNaN(percent)) throw new RangeError('a stereo separation that is no number');
  return Math.min(STEREO_SEPARATION.most, Math.max(STEREO_SEPARATION.least, percent));
}

/** Master gain bounds in dB; 0 (neutral) bypasses scaling. */
export const GAIN_DB = { least: -40, neutral: 0, most: 20 } as const;

/** Clamps to -40..20 (normalizing -0 to +0); throws RangeError on NaN. */
export function clampGainDb(db: number): number {
  if (Number.isNaN(db)) throw new RangeError('a master gain that is no number');
  const clamped = Math.min(GAIN_DB.most, Math.max(GAIN_DB.least, db));
  return clamped === GAIN_DB.neutral ? GAIN_DB.neutral : clamped;
}

/** Ordered by WASM wire code (0 = none, 1 = linear, 2 = cubic). */
export const INTERPOLATION_MODES = ['none', 'linear', 'cubic'] as const;
export type InterpolationMode = (typeof INTERPOLATION_MODES)[number];
export const DEFAULT_INTERPOLATION: InterpolationMode = 'linear';

export function nextInterpolation(mode: InterpolationMode): InterpolationMode {
  return INTERPOLATION_MODES[(INTERPOLATION_MODES.indexOf(mode) + 1) % INTERPOLATION_MODES.length] ?? DEFAULT_INTERPOLATION;
}

/** Ordered by WASM wire code (0 = off, 1 = a500, 2 = a1200); applies to MOD files only. */
export const MOD_FILTERS = ['off', 'a500', 'a1200'] as const;
export type ModFilter = (typeof MOD_FILTERS)[number];
export const DEFAULT_MOD_FILTER: ModFilter = 'off';

export function nextModFilter(model: ModFilter): ModFilter {
  return MOD_FILTERS[(MOD_FILTERS.indexOf(model) + 1) % MOD_FILTERS.length] ?? DEFAULT_MOD_FILTER;
}

/** Ordered by WASM wire code (0 = tracker, 1 = openmpt). */
export const PLAY_AS_MODES = ['tracker', 'openmpt'] as const;
export type PlayAs = (typeof PLAY_AS_MODES)[number];
export const DEFAULT_PLAY_AS: PlayAs = 'tracker';

export function nextPlayAs(mode: PlayAs): PlayAs {
  return PLAY_AS_MODES[(PLAY_AS_MODES.indexOf(mode) + 1) % PLAY_AS_MODES.length] ?? DEFAULT_PLAY_AS;
}

/** 'loop' wraps forever; 'pass' stops at the first revisited row (excluding pattern loops) or end of orders. */
export type PlaybackMode = 'loop' | 'pass';

export interface ChannelView {
  readonly active: boolean;
  /** 1-based; undefined before any instrument plays. */
  readonly instrument: number | undefined;
  /** 0-based index within the instrument's samples. */
  readonly sampleIndex: number | undefined;
  /** Frame offset in the sample. */
  readonly position: number;
  /** Sample frames per output frame. */
  readonly step: number;
  /** 0..1 post-envelope/fade/global; 0 when muted. */
  readonly level: number;
  /** 0..255 (128 = center). */
  readonly pan: number;
  /** 1..96. */
  readonly note: number | undefined;
  /** Output frame of last trigger. */
  readonly triggeredAt: number | undefined;
}

export interface EngineView {
  readonly order: number;
  readonly pattern: number;
  readonly row: number;
  readonly rows: number;
  readonly tick: number;
  readonly speed: number;
  readonly tempo: number;
  readonly globalVolume: number;
  /** Cumulative rendered output frames since load (not reset by seek). */
  readonly frames: number;
  /** Pass position in seconds (songFrame / sampleRate). */
  readonly seconds: number;
  readonly ended: boolean;
  /** Completed pass-end wraps in 'loop' mode; resets on seek. */
  readonly loopCount: number;
  readonly channels: readonly ChannelView[];
}

export type ToEngine =
  | {
      readonly kind: 'load';
      readonly id: number;
      readonly bytes: Uint8Array<ArrayBuffer>;
      readonly mode: PlaybackMode;
      /** 0-based subsong index; out-of-range falls back to 0. */
      readonly song: number;
      readonly playAs: PlayAs;
    }
  | { readonly kind: 'unload' }
  | { readonly kind: 'play' } | { readonly kind: 'pause' }
  | { readonly kind: 'seek'; readonly order: number; readonly row: number }
  | { readonly kind: 'seekTime'; readonly seconds: number }
  | { readonly kind: 'mute'; readonly channel: number; readonly muted: boolean }
  | { readonly kind: 'mode'; readonly mode: PlaybackMode }
  /** Persisted in the worklet across loads. */
  | { readonly kind: 'stereoSeparation'; readonly percent: number }
  /** Persisted in the worklet across loads. */
  | { readonly kind: 'interpolation'; readonly mode: InterpolationMode }
  /** Persisted in the worklet across loads. */
  | { readonly kind: 'modFilter'; readonly model: ModFilter };

export type FromEngine =
  | { readonly kind: 'loaded'; readonly id: number; readonly view: EngineView }
  | { readonly kind: 'view'; readonly id: number; readonly view: EngineView } // emitted while playing and after pause or seek
  | { readonly kind: 'ended'; readonly id: number; readonly view: EngineView }
  | { readonly kind: 'refused'; readonly id: number; readonly error: ModuleError };
