import {
  DEFAULT_MOD_FILTER,
  DEFAULT_INTERPOLATION,
  DEFAULT_PLAY_AS,
  STEREO_SEPARATION,
  type ModFilter,
  type InterpolationMode,
  type PlayAs,
} from '../engine/protocol.ts';
import { FORMAT_NAMES } from '../formats.ts';
import { MODULE_MAX_BYTES, type ImpulseField, type LoopName, type ModuleError, type ParseWarning } from '../module.ts';
import { PRODUCT } from '../product.ts';
import { unreachable } from '../result.ts';
import type { Failure } from './failure.ts';

export const BYTES_PER_KB = 1024;
export const BYTES_PER_MB = 1024 * BYTES_PER_KB;

/** Undefined at neutral (100%); exports keep song stereo width. */
export function separationNote(percent: number): string | undefined {
  if (percent === STEREO_SEPARATION.neutral) return undefined;
  return `Files keep the song's own stereo width (${STEREO_SEPARATION.neutral}%), not the ${percent}% you listen at.`;
}

export const INTERPOLATION_WORDS: { readonly [Mode in InterpolationMode]: { readonly name: string; readonly sound: string } } = {
  none: { name: 'Nearest', sound: 'Zero-order hold, crisp and aliased' },
  linear: { name: 'Linear', sound: 'smooth' },
  cubic: { name: 'Cubic', sound: 'smoother still' },
};

/** Undefined for DEFAULT_INTERPOLATION. */
export function interpolationNote(mode: InterpolationMode): string | undefined {
  if (mode === DEFAULT_INTERPOLATION) return undefined;
  return `Files are read with ${INTERPOLATION_WORDS[mode].name} interpolation, as you listen.`;
}

export const MOD_FILTER_WORDS: { readonly [Model in ModFilter]: string } = {
  off: 'Off',
  a500: 'A500',
  a1200: 'A1200',
};

export const MOD_FILTER_HINT = "Hardware low-pass and LED filter stage, on MOD files only.";

/** Undefined for DEFAULT_MOD_FILTER ('off'). */
export function modFilterNote(model: ModFilter): string | undefined {
  if (model === DEFAULT_MOD_FILTER) return undefined;
  return `MOD files are heard through the ${MOD_FILTER_WORDS[model]} filter, as you listen.`;
}

export const PLAY_AS_WORDS: { readonly [Mode in PlayAs]: string } = {
  tracker: 'Tracker',
  openmpt: 'OpenMPT',
};

export const PLAY_AS_HINT = "How files are read: each format's tracker, or OpenMPT.";

/** Undefined for DEFAULT_PLAY_AS ('tracker'). */
export function playAsNote(mode: PlayAs): string | undefined {
  if (mode === DEFAULT_PLAY_AS) return undefined;
  return `Files are read as ${PLAY_AS_WORDS[mode]} plays them, as you listen.`;
}

/** Every silent AudioError maps to the same user-facing sentence. */
export function failureWords(failure: Failure): string {
  switch (failure.kind) {
    case 'unreadable':
      return 'The browser could not read that file.';
    case 'notKept':
      return 'The browser did not keep this file. Add it again to play it.';
    case 'engineUnavailable':
      return 'The audio engine could not be loaded.';
    case 'silent':
      return 'This browser cannot make the sound.';
    case 'format':
      return formatWords(failure.error);
    default:
      return unreachable(failure);
  }
}

function formatWords(error: ModuleError): string {
  switch (error.kind) {
    case 'unknownFormat':
      return `That is not a module ${PRODUCT.name} plays.`;
    case 'tooLarge':
      return `That file is larger than ${MODULE_MAX_BYTES / BYTES_PER_MB} MB, more than any module holds.`;
    case 'refused':
      return refusedWords(FORMAT_NAMES[error.format], error.reason);
    default:
      return unreachable(error);
  }
}

function refusedWords(name: string, reason: Extract<ModuleError, { readonly kind: 'refused' }>['reason']): string {
  switch (reason.kind) {
    case 'oldVersion':
      return `That module is older than ${name} version 1.04.`;
    case 'invalidHeader':
      return `That ${name} module's header is wrong: ${reason.field}.`;
    case 'truncated':
      return `That ${name} module ends early, inside ${reason.what}.`;
    default:
      return unreachable(reason);
  }
}

// Must stay in sync with Rust ParseWarning::is_repair (verified against warning-details.txt in words.test.ts).
function isRepair(warning: ParseWarning): boolean {
  switch (warning.kind) {
    case 'truncated':
    case 'shortHeader':
    case 'orderOutOfRange':
    case 'restartOutOfRange':
    case 'speedOutOfRange':
    case 'tempoOutOfRange':
    case 'globalVolumeOutOfRange':
    case 'keymapOutOfRange':
    case 'vibratoTypeOutOfRange':
    case 'envelopePointsOutOfRange':
    case 'envelopeValueOutOfRange':
    case 'sampleVolumeOutOfRange':
    case 'sampleLoopOutOfRange':
    case 'sampleRateOutOfRange':
    case 'notePastModRange':
    case 'volumeOutOfRange':
    case 'impulseValueOutOfRange':
    case 'envelopeLoopCut':
    case 'patternRowsOutOfRange':
      return true;
    case 'envelopeSustainOutOfRange':
    case 'envelopeLoopOutOfRange':
    case 'sampleCountOutOfRange':
    case 'patternRowLeftOut':
    case 'cellsPastLastChannel':
    case 'samplePacked':
    case 'oplSilent':
    case 'noteOutOfRange':
    case 'effectNotPlayed':
    case 'volumeNotPlayed':
      return false;
    default:
      return unreachable(warning);
  }
}

export function counted(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? '' : 's'}`;
}

function plays(count: number): string {
  return count === 1 ? 'plays' : 'play';
}

/** One-line summary of unplayed/repaired parse warnings, or undefined if none. */
export function warningWords(warnings: readonly ParseWarning[]): string | undefined {
  let opl = 0;
  let packed = 0;
  let effects = 0;
  let volumes = 0;
  let notes = 0;
  let pastChannels = 0;
  let others = 0;
  let repaired = 0;
  for (const warning of warnings) {
    if (isRepair(warning)) repaired += 1;
    else if (warning.kind === 'oplSilent') opl += 1;
    else if (warning.kind === 'samplePacked') packed += 1;
    else if (warning.kind === 'effectNotPlayed') effects += warning.cells;
    else if (warning.kind === 'volumeNotPlayed') volumes += warning.cells;
    else if (warning.kind === 'noteOutOfRange') notes += warning.cells;
    else if (warning.kind === 'cellsPastLastChannel') pastChannels += warning.cells;
    else others += 1;
  }
  const unplayed = [
    ...(effects > 0 ? [counted(effects, 'effect')] : []),
    ...(volumes > 0 ? [counted(volumes, 'volume')] : []),
    ...(notes > 0 ? [`${counted(notes, 'note')} out of range`] : []),
    ...(pastChannels > 0 ? [`${counted(pastChannels, 'cell')} past channel 64`] : []),
    ...(others > 0 ? [counted(others, 'other part')] : []),
  ];
  const parts = [
    ...(opl > 0 ? ['OPL FM instruments are silent'] : []),
    ...(packed > 0 ? [`${counted(packed, 'sample')} ${packed === 1 ? 'is' : 'are'} silent`] : []),
    ...(unplayed.length > 0 ? [`Not played: ${unplayed.join(', ')}`] : []),
    ...(repaired > 0 ? [`Repaired while reading: ${counted(repaired, 'part')} of this file`] : []),
  ];
  return parts.length === 0 ? undefined : parts.join(' · ');
}

function loopWords(loopName: LoopName): string {
  return loopName === 'loop' ? 'loop' : 'sustain loop';
}

const FIELD_WORDS: Readonly<Record<ImpulseField, string>> = {
  songGlobalVolume: 'global volume',
  mixVolume: 'mix volume',
  separation: 'stereo separation',
  sampleGlobalVolume: 'global volume',
  instrumentGlobalVolume: 'global volume',
  fadeout: 'fadeout',
  pitchPanSeparation: 'pitch-pan separation',
  pitchPanCenter: 'pitch-pan center',
  volumeSwing: 'volume swing',
  panSwing: 'pan swing',
  filterCutoff: 'filter cutoff',
  filterResonance: 'filter resonance',
};

function opening(what: string): string {
  return `${what.charAt(0).toUpperCase()}${what.slice(1)}`;
}

/** One detail line per warning; must stay in sync with desktop player (test/fixtures/warning-details.txt). */
export function warningDetails(warnings: readonly ParseWarning[]): readonly string[] {
  return warnings.map((warning) => {
    switch (warning.kind) {
      case 'truncated':
        return `The file ends inside ${warning.what}: what is missing plays as silence`;
      case 'shortHeader':
        return `${opening(warning.what)} has a header of ${warning.bytes} bytes, shorter than its fields: the rest read as 0`;
      case 'orderOutOfRange':
        return `Order ${warning.order} names pattern ${warning.pattern}, which the file lacks: it plays as an empty pattern`;
      case 'restartOutOfRange':
        return `The restart order ${warning.restartOrder} lies past the song's end: the song restarts from its first order`;
      case 'speedOutOfRange':
        return `Speed ${warning.speed} is out of range: the tracker's default plays`;
      case 'tempoOutOfRange':
        return `Tempo ${warning.tempo} is out of range: the tracker's default plays`;
      case 'globalVolumeOutOfRange':
        return `Global volume ${warning.globalVolume} is out of range: 64 plays`;
      case 'keymapOutOfRange':
        return `${opening(warning.what)}: ${counted(warning.notes, 'note')} ${warning.notes === 1 ? 'names' : 'name'} a sample it lacks and ${plays(warning.notes)} its first`;
      case 'vibratoTypeOutOfRange':
        return `${opening(warning.what)}: auto-vibrato type ${warning.vibratoType} plays as a sine`;
      case 'envelopePointsOutOfRange':
        return `${opening(warning.what)}: its ${warning.envelope} envelope keeps ${warning.kept} of its ${warning.points} points`;
      case 'envelopeValueOutOfRange':
        return `${opening(warning.what)}: ${counted(warning.points, 'point')} of its ${warning.envelope} envelope out of range ${plays(warning.points)} at an end of the range`;
      case 'envelopeSustainOutOfRange':
        return `${opening(warning.what)}: its ${warning.envelope} envelope's sustain point lies past its end: it does not sustain`;
      case 'envelopeLoopOutOfRange':
        return `${opening(warning.what)}: its ${warning.envelope} envelope's ${loopWords(warning.loopName)} is out of range: it does not ${warning.loopName === 'loop' ? 'loop' : 'sustain'}`;
      case 'sampleVolumeOutOfRange':
        return `${opening(warning.what)}: volume ${warning.volume} plays at 64`;
      case 'sampleLoopOutOfRange':
        return `${opening(warning.what)}: its ${loopWords(warning.loopName)} runs past its end or is too short: cut to the sample, or not played`;
      case 'sampleRateOutOfRange':
        return `${opening(warning.what)}: rate ${warning.rate} Hz is out of range: the tracker's reading plays`;
      case 'samplePacked':
        return `${opening(warning.what)} is stored packed or as an FM patch, which this player does not read: it is silent`;
      case 'oplSilent':
        return `${opening(warning.what)} is of a type ${FORMAT_NAMES.s3m} does not define: it is silent`;
      case 'noteOutOfRange':
        return `${opening(warning.what)}: ${counted(warning.cells, 'note')} past B-7 ${plays(warning.cells)} no note`;
      case 'notePastModRange':
        return `${opening(warning.what)}: ${counted(warning.cells, 'note')} outside the 3-octave MOD range ${plays(warning.cells)} held within them`;
      case 'volumeOutOfRange':
        return `${opening(warning.what)}: ${counted(warning.cells, 'volume')} above 64 ${plays(warning.cells)} at 64`;
      case 'effectNotPlayed':
        return `${opening(warning.what)}: ${counted(warning.cells, 'effect')} not played`;
      case 'volumeNotPlayed':
        return `${opening(warning.what)}: ${counted(warning.cells, 'volume')} not played`;
      case 'impulseValueOutOfRange':
        return `${opening(warning.what)}: ${FIELD_WORDS[warning.field]} ${warning.value} plays at ${warning.played}`;
      case 'envelopeLoopCut':
        return `${opening(warning.what)}: its ${warning.envelope} envelope's ${loopWords(warning.loopName)} ends before it starts or past its last point: it is cut to its points`;
      case 'sampleCountOutOfRange':
        return `The file holds ${warning.samples} samples: this player reads the first 255 and plays none past them`;
      case 'patternRowsOutOfRange':
        return `${opening(warning.what)}'s row count ${warning.rows} is out of range: it plays as 64 empty rows`;
      case 'patternRowLeftOut':
        return `${opening(warning.what)} has 1024 rows: this player plays the first 1023`;
      case 'cellsPastLastChannel':
        return `${opening(warning.what)}: ${counted(warning.cells, 'cell')} past channel 64 not played`;
      default:
        return unreachable(warning);
    }
  });
}
