// Decodes WASM binary projections (LTWP/LTWS/LTWE/LTWT v1) into owned structured-cloneable values.
// Lazy TextDecoder: AudioWorkletGlobalScope lacks TextDecoder, so module load must not construct one.
import type { ReadFormat } from './formats.ts';
import type {
  CellWords,
  Envelope,
  EnvelopeName,
  ExtraOrders,
  ImpulseField,
  LoopName,
  FarField,
  FilePart,
  FilterMacro,
  ImpulseEnvelope,
  ImpulseInstrument,
  ImpulseParts,
  ImpulseSample,
  Instrument,
  InstrumentPart,
  ItField,
  ModField,
  Module,
  ModuleError,
  MtmField,
  OneOrMore,
  Parsed,
  ParseWarning,
  Pattern,
  PatternPart,
  PlaybackRules,
  S3mField,
  Sample,
  SampleLoop,
  SamplePart,
  Six69Field,
  StmField,
  Tuning,
  UltField,
  VibratoType,
  XmField,
  XmRefusal,
} from './module.ts';
import { MODULE_FORMATS, MODULE_MAX_BYTES, RULE_VALUES } from './module.ts';
import type { PassFacts } from './wasm-host.ts';

const MAGIC_PARSED = new Uint8Array([0x4c, 0x54, 0x57, 0x50, 0x01]);
const MAGIC_ERROR = new Uint8Array([0x4c, 0x54, 0x57, 0x45, 0x01]);
const MAGIC_CELL_WORDS = new Uint8Array([0x4c, 0x54, 0x57, 0x53, 0x01]);
const MAGIC_PASS = new Uint8Array([0x4c, 0x54, 0x57, 0x54, 0x01]);

const IS_HOST_LITTLE_ENDIAN = new Uint8Array(new Uint16Array([1]).buffer)[0] === 1;

const VIBRATO_ORDER: readonly VibratoType[] = [0, 1, 2, 3, 4];
const S3M_FIELDS: readonly S3mField[] = ['file type', 'sample format', 'orders', 'instruments'];
const MTM_FIELDS: readonly MtmField[] = ['version', 'orders', 'rows', 'channels'];
const SIX69_FIELDS: readonly Six69Field[] = ['sample length', 'orders'];
const STM_FIELDS: readonly StmField[] = ['version', 'patterns', 'global volume', 'instruments', 'orders'];
const ULT_FIELDS: readonly UltField[] = ['version', 'orders', 'channels'];
const FAR_FIELDS: readonly FarField[] = ['file type', 'header length', 'orders'];
const MOD_FIELDS: readonly ModField[] = ['orders', 'samples'];
const IT_FIELDS: readonly ItField[] = ['instruments', 'samples', 'orders'];


let lazyUtf8Decoder: TextDecoder | undefined;

class ProjectionDecodeFailure extends Error {}

function decodeUtf8(slice: Uint8Array, label: string): string {
  if (slice.length === 0) return '';
  lazyUtf8Decoder ??= new TextDecoder('utf-8', { fatal: true });
  try {
    return lazyUtf8Decoder.decode(slice);
  } catch {
    throw new ProjectionDecodeFailure(`invalid UTF-8 in ${label}`);
  }
}

class BinaryReader {
  readonly #bytes: Uint8Array;
  readonly #view: DataView;
  #pos = 0;

  constructor(bytes: Uint8Array) {
    this.#bytes = bytes;
    this.#view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }

  finish(): void {
    if (this.#pos !== this.#bytes.length) {
      throw new ProjectionDecodeFailure(`trailing bytes (${this.#bytes.length - this.#pos} remaining)`);
    }
  }

  #advance(count: number, label: string): number {
    if (count < 0 || this.#pos + count > this.#bytes.length) {
      throw new ProjectionDecodeFailure(`truncated packet while reading ${label}`);
    }
    const start = this.#pos;
    this.#pos = start + count;
    return start;
  }

  #take(count: number, label: string): Uint8Array {
    const start = this.#advance(count, label);
    return this.#bytes.subarray(start, start + count);
  }

  expectMagic(expected: Uint8Array): void {
    const head = this.#take(expected.length, 'magic');
    for (let i = 0; i < expected.length; i++) {
      if (head[i] !== expected[i]) {
        throw new ProjectionDecodeFailure('invalid binary magic');
      }
    }
  }

  readU8(label: string): number {
    return this.#view.getUint8(this.#advance(1, label));
  }

  readU16(label: string): number {
    return this.#view.getUint16(this.#advance(2, label), true);
  }

  readU32(label: string): number {
    return this.#view.getUint32(this.#advance(4, label), true);
  }

  readF64(label: string): number {
    return this.#view.getFloat64(this.#advance(8, label), true);
  }

  readExactInt(min: number, max: number, label: string): number {
    const v = this.readF64(label);
    if (!Number.isSafeInteger(v) || Object.is(v, -0) || v < min || v > max) {
      throw new ProjectionDecodeFailure(
        `expected exact integer in ${String(min)}..=${String(max)} for ${label}, got ${Object.is(v, -0) ? '-0' : String(v)}`,
      );
    }
    return v;
  }

  readOwnedUint8Array(len: number, label: string): Uint8Array<ArrayBuffer> {
    const raw = this.#take(len, label);
    const copy = new Uint8Array(new ArrayBuffer(len));
    copy.set(raw);
    return copy;
  }

  readOwnedFloat32Array(label: string): Float32Array<ArrayBuffer> {
    const len = this.readU32(`${label}.len`);
    if (this.#pos + len * 4 > this.#bytes.length) {
      throw new ProjectionDecodeFailure(`truncated packet while reading ${label}`);
    }
    const ab = new ArrayBuffer(len * 4);
    if (IS_HOST_LITTLE_ENDIAN) {
      const raw = this.#take(len * 4, label);
      new Uint8Array(ab).set(raw);
      return new Float32Array(ab);
    }
    const outView = new DataView(ab);
    for (let i = 0; i < len; i++) {
      outView.setUint32(i * 4, this.#view.getUint32(this.#pos, true), false);
      this.#pos += 4;
    }
    return new Float32Array(ab);
  }

  readOwnedFloat64Array(len: number, label: string): Float64Array<ArrayBuffer> {
    if (this.#pos + len * 8 > this.#bytes.length) {
      throw new ProjectionDecodeFailure(`truncated packet while reading ${label}`);
    }
    const ab = new ArrayBuffer(len * 8);
    if (IS_HOST_LITTLE_ENDIAN) {
      const raw = this.#take(len * 8, label);
      new Uint8Array(ab).set(raw);
      return new Float64Array(ab);
    }
    const out = new Float64Array(ab);
    for (let i = 0; i < len; i++) {
      out[i] = this.readF64(label);
    }
    return out;
  }

  readStr(label: string): string {
    const len = this.readU32(`${label}.len`);
    const slice = this.#take(len, label);
    return decodeUtf8(slice, label);
  }

  readOptTag(label: string): boolean {
    const tag = this.readU8(label);
    if (tag === 0) return false;
    if (tag === 1) return true;
    throw new ProjectionDecodeFailure(`invalid option tag ${String(tag)} for ${label}`);
  }

  readOpt<T>(label: string, readItem: () => T): T | undefined {
    return this.readOptTag(label) ? readItem() : undefined;
  }

  readVec<T>(label: string, readItem: () => T): readonly T[] {
    const len = this.readU32(`${label}.len`);
    const items: T[] = [];
    for (let i = 0; i < len; i++) items.push(readItem());
    return items;
  }
}

function fromClosedTag<T>(list: readonly T[], tag: number, label: string): T {
  const item = list[tag];
  if (item === undefined) throw new ProjectionDecodeFailure(`invalid tag ${String(tag)} for ${label}`);
  return item;
}

function decodePlaybackRules(reader: BinaryReader): PlaybackRules {
  const read = <Rule extends keyof PlaybackRules>(rule: Rule): PlaybackRules[Rule] =>
    fromClosedTag(RULE_VALUES[rule], reader.readU8(`rules.${rule}`), `rules.${rule}`);
  return {
    commands: read('commands'),
    periods: read('periods'),
    periodLimits: read('periodLimits'),
    effectMemory: read('effectMemory'),
    volumeSlides: read('volumeSlides'),
    firstTickWaves: read('firstTickWaves'),
    tremoloDepth: read('tremoloDepth'),
    panLaw: read('panLaw'),
    tickFrames: read('tickFrames'),
    tempoFrom: read('tempoFrom'),
    retrigger: read('retrigger'),
    delayedSample: read('delayedSample'),
    sampleVolume: read('sampleVolume'),
    offsetPastLoop: read('offsetPastLoop'),
    gainRamp: read('gainRamp'),
    tremorCount: read('tremorCount'),
    glissando: read('glissando'),
    noteOffset: read('noteOffset'),
    middleCNotes: read('middleCNotes'),
    relativeNotes: read('relativeNotes'),
    tonePortaOnStopped: read('tonePortaOnStopped'),
    sampleFinetune: read('sampleFinetune'),
    sampleLoops: read('sampleLoops'),
    arpeggio: read('arpeggio'),
    extendedPan: read('extendedPan'),
    randomWave: read('randomWave'),
    patternDelayRepeats: read('patternDelayRepeats'),
    channelFinetune: read('channelFinetune'),
    setFinetune: read('setFinetune'),
    missingPattern: read('missingPattern'),
    sampleEndDecay: read('sampleEndDecay'),
    modFilterRule: read('modFilterRule'),
    impulseFilter: read('impulseFilter'),
    impulseExtensions: read('impulseExtensions'),
  };
}

function decodeSampleLoop(reader: BinaryReader, label: string): SampleLoop {
  const loopTag = reader.readU8(`${label}.kind`);
  if (loopTag === 0) return { kind: 'none' };
  if (loopTag !== 1 && loopTag !== 2) throw new ProjectionDecodeFailure(`invalid ${label} tag ${String(loopTag)}`);
  return {
    kind: loopTag === 1 ? 'forward' : 'pingpong',
    start: reader.readF64(`${label}.start`),
    length: reader.readF64(`${label}.length`),
  };
}

function decodeSample(reader: BinaryReader): Sample {
  const name = reader.readStr('sample.name');
  const data = reader.readOwnedFloat32Array('sample.data');
  const rightData = reader.readOpt('sample.rightData', () => reader.readOwnedFloat32Array('sample.rightData'));
  const opl = reader.readOpt('sample.opl', () => reader.readOwnedUint8Array(reader.readU32('sample.opl.len'), 'sample.opl'));
  const loop = decodeSampleLoop(reader, 'sample.loop');
  const volume = reader.readF64('sample.volume');
  const panning = reader.readOpt('sample.panning', () => reader.readF64('sample.panning'));
  const tuningTag = reader.readU8('sample.tuning.kind');
  let tuning: Tuning;
  if (tuningTag === 0) {
    tuning = {
      kind: 'relative',
      relativeNote: reader.readF64('sample.tuning.relativeNote'),
      finetune: reader.readF64('sample.tuning.finetune'),
    };
  } else if (tuningTag === 1) {
    tuning = { kind: 'middleC', rate: reader.readF64('sample.tuning.rate') };
  } else {
    throw new ProjectionDecodeFailure(`invalid sample.tuning tag ${String(tuningTag)}`);
  }
  return {
    name,
    data,
    ...(rightData !== undefined ? { rightData } : {}),
    ...(opl !== undefined ? { opl } : {}),
    loop,
    volume,
    panning,
    tuning,
  };
}

function decodeEnvelope(reader: BinaryReader): Envelope | undefined {
  return reader.readOpt('envelope', (): Envelope => {
    const rawPoints = reader.readVec('envelope.points', () => [
      reader.readF64('envelope.tick'),
      reader.readF64('envelope.value'),
    ] as const);
    const [head, ...tail] = rawPoints;
    if (head === undefined) throw new ProjectionDecodeFailure('empty envelope points');
    const points: OneOrMore<readonly [number, number]> = [head, ...tail];
    const sustainPoint = reader.readOpt('envelope.sustainPoint', () => reader.readF64('envelope.sustainPoint'));
    const loopStart = reader.readOpt('envelope.loopStart', () => reader.readF64('envelope.loopStart'));
    const loopEnd = reader.readOpt('envelope.loopEnd', () => reader.readF64('envelope.loopEnd'));
    return { points, sustainPoint, loopStart, loopEnd };
  });
}

function decodeInstrument(reader: BinaryReader): Instrument {
  const name = reader.readStr('instrument.name');
  const samples = reader.readVec('instrument.samples', () => decodeSample(reader));
  const keymapLen = reader.readU32('instrument.keymap.len');
  const keymap = reader.readOwnedUint8Array(keymapLen, 'instrument.keymap');
  const volumeEnvelope = decodeEnvelope(reader);
  const panningEnvelope = decodeEnvelope(reader);
  const vibratoType = fromClosedTag(
    VIBRATO_ORDER,
    reader.readExactInt(0, 4, 'instrument.vibratoType'),
    'instrument.vibratoType',
  );
  const vibratoSweep = reader.readF64('instrument.vibratoSweep');
  const vibratoDepth = reader.readF64('instrument.vibratoDepth');
  const vibratoRate = reader.readF64('instrument.vibratoRate');
  const fadeout = reader.readF64('instrument.fadeout');
  return {
    name,
    samples,
    keymap,
    volumeEnvelope,
    panningEnvelope,
    vibratoType,
    vibratoSweep,
    vibratoDepth,
    vibratoRate,
    fadeout,
  };
}

const VIBRATO_WAVE_ORDER: readonly ImpulseSample['autoVibrato']['wave'][] = ['sine', 'rampDown', 'square', 'random', 'rampUp'];
const NEW_NOTE_ACTION_ORDER: readonly ImpulseInstrument['newNoteAction'][] = ['cut', 'continue', 'noteOff', 'noteFade'];
const DUPLICATE_CHECK_ORDER: readonly ImpulseInstrument['duplicateCheck'][] = ['off', 'note', 'sample', 'instrument'];
const DUPLICATE_ACTION_ORDER: readonly ImpulseInstrument['duplicateAction'][] = ['cut', 'noteOff', 'noteFade'];
const PITCH_TARGET_ORDER: readonly ImpulseInstrument['pitchEnvelopeTarget'][] = ['pitch', 'filterCutoff'];
// Tag 0 = none; tags 1..2 index MACRO_TARGET_ORDER.
const MACRO_TARGET_ORDER: readonly FilterMacro['target'][] = ['cutoff', 'resonance'];

function readOptByte(reader: BinaryReader, label: string): number | undefined {
  return reader.readOpt(label, () => reader.readExactInt(0, 255, label));
}

function decodeImpulseEnvelope(reader: BinaryReader): ImpulseEnvelope | undefined {
  return reader.readOpt('impulse.envelope', (): ImpulseEnvelope => {
    const nodes = reader.readVec('impulse.envelope.nodes', () => [
      reader.readExactInt(0, 65535, 'impulse.envelope.tick'),
      reader.readExactInt(0, 64, 'impulse.envelope.value'),
    ] as const);
    const [head, ...tail] = nodes;
    if (head === undefined) throw new ProjectionDecodeFailure('empty impulse envelope nodes');
    const enabled = reader.readOptTag('impulse.envelope.enabled');
    const span = (label: string): readonly [number, number] | undefined =>
      reader.readOpt(label, () => [reader.readExactInt(0, 255, label), reader.readExactInt(0, 255, label)] as const);
    const loop = span('impulse.envelope.loop');
    const sustain = span('impulse.envelope.sustain');
    return { nodes: [head, ...tail], enabled, loop, sustain, carry: reader.readOptTag('impulse.envelope.carry') };
  });
}

function decodeImpulseInstrument(reader: BinaryReader): ImpulseInstrument {
  const name = reader.readStr('impulse.instrument.name');
  const newNoteAction = fromClosedTag(NEW_NOTE_ACTION_ORDER, reader.readU8('impulse.instrument.newNoteAction'), 'impulse.instrument.newNoteAction');
  const duplicateCheck = fromClosedTag(DUPLICATE_CHECK_ORDER, reader.readU8('impulse.instrument.duplicateCheck'), 'impulse.instrument.duplicateCheck');
  const duplicateAction = fromClosedTag(DUPLICATE_ACTION_ORDER, reader.readU8('impulse.instrument.duplicateAction'), 'impulse.instrument.duplicateAction');
  const fadeout = reader.readExactInt(0, 1024, 'impulse.instrument.fadeout');
  const pitchPanSeparation = reader.readExactInt(-32, 32, 'impulse.instrument.pitchPanSeparation');
  const pitchPanCenter = reader.readExactInt(0, 119, 'impulse.instrument.pitchPanCenter');
  const globalVolume = reader.readExactInt(0, 128, 'impulse.instrument.globalVolume');
  const pan = readOptByte(reader, 'impulse.instrument.pan');
  const volumeSwing = reader.readExactInt(0, 100, 'impulse.instrument.volumeSwing');
  const panSwing = reader.readExactInt(0, 64, 'impulse.instrument.panSwing');
  const filterCutoff = readOptByte(reader, 'impulse.instrument.filterCutoff');
  const filterResonance = readOptByte(reader, 'impulse.instrument.filterResonance');
  const keyboard = reader.readOwnedUint8Array(reader.readU32('impulse.instrument.keyboard.len'), 'impulse.instrument.keyboard');
  const volumeEnvelope = decodeImpulseEnvelope(reader);
  const panEnvelope = decodeImpulseEnvelope(reader);
  const pitchEnvelope = decodeImpulseEnvelope(reader);
  const pitchEnvelopeTarget = fromClosedTag(PITCH_TARGET_ORDER, reader.readU8('impulse.instrument.pitchEnvelopeTarget'), 'impulse.instrument.pitchEnvelopeTarget');
  return {
    name,
    newNoteAction,
    duplicateCheck,
    duplicateAction,
    fadeout,
    pitchPanSeparation,
    pitchPanCenter,
    globalVolume,
    pan,
    volumeSwing,
    panSwing,
    filterCutoff,
    filterResonance,
    keyboard,
    volumeEnvelope,
    panEnvelope,
    pitchEnvelope,
    pitchEnvelopeTarget,
  };
}

function decodeImpulse(reader: BinaryReader): ImpulseParts | undefined {
  if (!reader.readOptTag('module.impulse')) return undefined;
  const flags = {
    stereo: reader.readOptTag('impulse.flags.stereo'),
    linearSlides: reader.readOptTag('impulse.flags.linearSlides'),
    oldEffects: reader.readOptTag('impulse.flags.oldEffects'),
    compatibleGxx: reader.readOptTag('impulse.flags.compatibleGxx'),
  };
  const globalVolume = reader.readExactInt(0, 128, 'impulse.globalVolume');
  const mixVolume = reader.readExactInt(0, 128, 'impulse.mixVolume');
  const separation = reader.readExactInt(0, 128, 'impulse.separation');
  const channels = Array.from({ length: 64 }, () => ({
    pan: reader.readExactInt(0, 100, 'impulse.channel.pan'),
    volume: reader.readExactInt(0, 64, 'impulse.channel.volume'),
    enabled: reader.readOptTag('impulse.channel.enabled'),
  }));
  const readMacro = (): FilterMacro | undefined => {
    const tag = reader.readU8('impulse.macro');
    if (tag === 0) return undefined;
    return { target: fromClosedTag(MACRO_TARGET_ORDER, tag - 1, 'impulse.macro'), value: readOptByte(reader, 'impulse.macro.value') };
  };
  const parametered = Array.from({ length: 16 }, readMacro);
  const fixed = Array.from({ length: 128 }, readMacro);
  const samples = reader.readVec('impulse.samples', (): ImpulseSample => {
    const sampleGlobalVolume = reader.readExactInt(0, 64, 'impulse.sample.globalVolume');
    const pan = readOptByte(reader, 'impulse.sample.pan');
    const sustainLoop = decodeSampleLoop(reader, 'impulse.sample.sustainLoop');
    const wave = fromClosedTag(VIBRATO_WAVE_ORDER, reader.readU8('impulse.sample.vibrato.wave'), 'impulse.sample.vibrato.wave');
    const speed = reader.readExactInt(0, 255, 'impulse.sample.vibrato.speed');
    const depth = reader.readExactInt(0, 255, 'impulse.sample.vibrato.depth');
    const rate = reader.readExactInt(0, 255, 'impulse.sample.vibrato.rate');
    return { globalVolume: sampleGlobalVolume, pan, sustainLoop, autoVibrato: { wave, speed, depth, rate } };
  });
  const instruments = reader.readOpt('impulse.instruments', () =>
    reader.readVec('impulse.instruments', () =>
      reader.readOpt('impulse.instrument', () => decodeImpulseInstrument(reader)),
    ),
  );
  return { song: { flags, macros: { parametered, fixed }, globalVolume, mixVolume, separation, channels }, samples, instruments };
}

function decodeModuleBody(reader: BinaryReader): Module {
  const format = fromClosedTag(MODULE_FORMATS, reader.readU8('module.format'), 'module.format');
  const rules = decodePlaybackRules(reader);
  const title = reader.readStr('module.title');
  const tracker = reader.readStr('module.tracker');
  const channels = reader.readF64('module.channels');
  const channelPans = reader.readOpt('module.channelPans', () =>
    reader.readVec('module.channelPans', () => reader.readF64('module.channelPans')),
  );
  const orders = reader.readVec('module.orders', () => reader.readExactInt(0, 255, 'module.orders'));
  const sequenceEnds = reader.readVec('module.sequenceEnds', () => reader.readF64('module.sequenceEnds'));
  const jumpTargets = reader.readOpt('module.jumpTargets', () =>
    reader.readVec('module.jumpTargets', () => reader.readF64('module.jumpTargets')),
  );
  const restartOrder = reader.readF64('module.restartOrder');
  const patterns = reader.readVec('module.patterns', (): Pattern => {
    const rows = reader.readF64('pattern.rows');
    const cells = reader.readOwnedUint8Array(reader.readU32('pattern.cells.len'), 'pattern.cells');
    return { rows, cells };
  });
  const instruments = reader.readVec('module.instruments', () => decodeInstrument(reader));
  const defaultSpeed = reader.readF64('module.defaultSpeed');
  const defaultTempo = reader.readF64('module.defaultTempo');
  const globalVolume = reader.readF64('module.globalVolume');
  const amplification = reader.readF64('module.amplification');
  const extraOrders = reader.readOpt('module.extraOrders', (): ExtraOrders => ({
    orders: reader.readVec('module.extraOrders.orders', () => reader.readExactInt(0, 255, 'module.extraOrders.orders')),
    nextOrder: reader.readVec('module.extraOrders.nextOrder', () => reader.readExactInt(0, 65535, 'module.extraOrders.nextOrder')),
    jumpTargets: reader.readVec('module.extraOrders.jumpTargets', () => reader.readExactInt(0, 65535, 'module.extraOrders.jumpTargets')),
    fileScanOrder: reader.readVec('module.extraOrders.fileScanOrder', () => reader.readExactInt(0, 65535, 'module.extraOrders.fileScanOrder')),
  }));
  const message = reader.readOpt('module.message', () =>
    reader.readVec('module.message', () => reader.readStr('module.message')),
  );
  const impulse = decodeImpulse(reader);
  if ((format === 'it') !== (impulse !== undefined)) {
    throw new ProjectionDecodeFailure(`a ${format} module ${impulse === undefined ? 'without' : 'with'} Impulse Tracker parts`);
  }
  return {
    format,
    rules,
    title,
    tracker,
    channels,
    channelPans,
    orders,
    sequenceEnds,
    jumpTargets,
    restartOrder,
    patterns,
    instruments,
    defaultSpeed,
    defaultTempo,
    globalVolume,
    amplification,
    ...(message !== undefined ? { message } : {}),
    ...(extraOrders !== undefined ? { extraOrders } : {}),
    ...(impulse !== undefined ? { impulse } : {}),
  };
}

function decodeInstrumentPart(reader: BinaryReader): InstrumentPart {
  return `instrument ${reader.readExactInt(1, 255, 'instrumentPart')}`;
}

function decodeSamplePart(reader: BinaryReader): SamplePart {
  const inst = reader.readExactInt(1, 255, 'samplePart.instrument');
  const samp = reader.readExactInt(1, 32, 'samplePart.sample');
  return `instrument ${inst} sample ${samp}`;
}

function decodePatternPart(reader: BinaryReader): PatternPart {
  return `pattern ${reader.readExactInt(0, 255, 'patternPart')}`;
}

function decodeFilePart(reader: BinaryReader): FilePart {
  const tag = reader.readU8('filePart.kind');
  switch (tag) {
    case 0:
      return 'the header';
    case 1:
      return 'the order table';
    case 2:
      return decodePatternPart(reader);
    case 3:
      return decodeInstrumentPart(reader);
    case 4:
      return decodeSamplePart(reader);
    case 5:
      return `track ${reader.readExactInt(1, 65535, 'trackPart')}`;
    default:
      throw new ProjectionDecodeFailure(`invalid FilePart tag ${String(tag)}`);
  }
}

const ENVELOPE_NAME_ORDER: readonly EnvelopeName[] = ['volume', 'panning', 'pitch'];

function decodeEnvelopeName(reader: BinaryReader): EnvelopeName {
  return fromClosedTag(ENVELOPE_NAME_ORDER, reader.readU8('envelopeName'), 'envelopeName');
}

const LOOP_NAME_ORDER: readonly LoopName[] = ['loop', 'sustain'];

// Wire tag order must match crates/lighttracker-wasm/src/wire_diag_encode.rs.
const IMPULSE_FIELD_ORDER: readonly ImpulseField[] = [
  'songGlobalVolume',
  'mixVolume',
  'separation',
  'sampleGlobalVolume',
  'instrumentGlobalVolume',
  'fadeout',
  'pitchPanSeparation',
  'pitchPanCenter',
  'volumeSwing',
  'panSwing',
  'filterCutoff',
  'filterResonance',
];

function decodeParseWarning(reader: BinaryReader): ParseWarning {
  const tag = reader.readU8('warning.kind');
  switch (tag) {
    case 0:
      return { kind: 'truncated', what: decodeFilePart(reader) };
    case 1:
      return {
        kind: 'shortHeader',
        what: decodeFilePart(reader),
        bytes: reader.readExactInt(0, 65535, 'warning.bytes'),
      };
    case 2:
      return {
        kind: 'orderOutOfRange',
        order: reader.readExactInt(0, 65535, 'warning.order'),
        pattern: reader.readExactInt(0, 255, 'warning.pattern'),
      };
    case 3:
      return {
        kind: 'restartOutOfRange',
        restartOrder: reader.readExactInt(0, 65535, 'warning.restartOrder'),
      };
    case 4:
      return { kind: 'speedOutOfRange', speed: reader.readExactInt(0, 65535, 'warning.speed') };
    case 5:
      return { kind: 'tempoOutOfRange', tempo: reader.readExactInt(0, 65535, 'warning.tempo') };
    case 6:
      return {
        kind: 'globalVolumeOutOfRange',
        globalVolume: reader.readExactInt(0, 255, 'warning.globalVolume'),
      };
    case 7:
      return {
        kind: 'keymapOutOfRange',
        what: decodeInstrumentPart(reader),
        notes: reader.readExactInt(1, 96, 'warning.notes'),
      };
    case 8:
      return {
        kind: 'vibratoTypeOutOfRange',
        what: decodeInstrumentPart(reader),
        vibratoType: reader.readExactInt(0, 255, 'warning.vibratoType'),
      };
    case 9:
      return {
        kind: 'envelopePointsOutOfRange',
        what: decodeInstrumentPart(reader),
        envelope: decodeEnvelopeName(reader),
        points: reader.readExactInt(0, 255, 'warning.points'),
        kept: reader.readExactInt(1, 255, 'warning.kept'),
      };
    case 10:
      return {
        kind: 'envelopeValueOutOfRange',
        what: decodeInstrumentPart(reader),
        envelope: decodeEnvelopeName(reader),
        points: reader.readExactInt(0, 255, 'warning.points'),
      };
    case 11:
      return {
        kind: 'envelopeSustainOutOfRange',
        what: decodeInstrumentPart(reader),
        envelope: decodeEnvelopeName(reader),
        sustainPoint: reader.readExactInt(0, 255, 'warning.sustainPoint'),
      };
    case 12:
      return {
        kind: 'envelopeLoopOutOfRange',
        what: decodeInstrumentPart(reader),
        envelope: decodeEnvelopeName(reader),
        loopName: fromClosedTag(LOOP_NAME_ORDER, reader.readU8('warning.loopName'), 'warning.loopName'),
        loopStart: reader.readExactInt(0, 255, 'warning.loopStart'),
        loopEnd: reader.readExactInt(0, 255, 'warning.loopEnd'),
      };
    case 13:
      return {
        kind: 'sampleVolumeOutOfRange',
        what: decodeSamplePart(reader),
        volume: reader.readExactInt(0, 255, 'warning.volume'),
      };
    case 14:
      return {
        kind: 'sampleLoopOutOfRange',
        what: decodeSamplePart(reader),
        loopName: fromClosedTag(LOOP_NAME_ORDER, reader.readU8('warning.loopName'), 'warning.loopName'),
        loopStart: reader.readExactInt(0, 0xffff_ffff, 'warning.loopStart'),
        loopLength: reader.readExactInt(-4_294_967_295, 4_294_967_295, 'warning.loopLength'),
      };
    case 15:
      return {
        kind: 'sampleRateOutOfRange',
        what: decodeSamplePart(reader),
        rate: reader.readExactInt(0, 0xffff_ffff, 'warning.rate'),
      };
    case 16:
      return { kind: 'samplePacked', what: decodeSamplePart(reader) };
    case 17:
      return { kind: 'oplSilent', what: decodeInstrumentPart(reader) };
    case 18:
      return {
        kind: 'noteOutOfRange',
        what: decodePatternPart(reader),
        cells: reader.readExactInt(1, 33_554_432, 'warning.cells'),
      };
    case 19:
      return {
        kind: 'notePastModRange',
        what: decodePatternPart(reader),
        cells: reader.readExactInt(1, 33_554_432, 'warning.cells'),
      };
    case 20:
      return {
        kind: 'volumeOutOfRange',
        what: decodePatternPart(reader),
        cells: reader.readExactInt(1, 33_554_432, 'warning.cells'),
      };
    case 21:
      return {
        kind: 'effectNotPlayed',
        what: decodePatternPart(reader),
        cells: reader.readExactInt(1, 33_554_432, 'warning.cells'),
      };
    case 22:
      return {
        kind: 'volumeNotPlayed',
        what: decodePatternPart(reader),
        cells: reader.readExactInt(1, 33_554_432, 'warning.cells'),
      };
    case 23:
      return {
        kind: 'impulseValueOutOfRange',
        what: decodeFilePart(reader),
        field: fromClosedTag(IMPULSE_FIELD_ORDER, reader.readU8('warning.field'), 'warning.field'),
        value: reader.readExactInt(-2_147_483_648, 2_147_483_647, 'warning.value'),
        played: reader.readExactInt(-2_147_483_648, 2_147_483_647, 'warning.played'),
      };
    case 24:
      return {
        kind: 'envelopeLoopCut',
        what: decodeInstrumentPart(reader),
        envelope: decodeEnvelopeName(reader),
        loopName: fromClosedTag(LOOP_NAME_ORDER, reader.readU8('warning.loopName'), 'warning.loopName'),
      };
    case 25:
      return { kind: 'sampleCountOutOfRange', samples: reader.readExactInt(256, 0xffff, 'warning.samples') };
    case 26:
      return { kind: 'patternRowsOutOfRange', what: decodePatternPart(reader), rows: reader.readExactInt(0, 0xffff, 'warning.rows') };
    case 27:
      return { kind: 'patternRowLeftOut', what: decodePatternPart(reader) };
    case 28:
      return {
        kind: 'cellsPastLastChannel',
        what: decodePatternPart(reader),
        cells: reader.readExactInt(1, 33_554_432, 'warning.cells'),
      };
    default:
      throw new ProjectionDecodeFailure(`invalid ParseWarning tag ${String(tag)}`);
  }
}

function decodeXmField(reader: BinaryReader): XmField {
  const tag = reader.readU8('xmField');
  switch (tag) {
    case 0:
      return 'header size';
    case 1:
      return 'channels';
    case 2:
      return 'song length';
    case 3:
      return 'patterns';
    case 4:
      return 'instruments';
    case 5:
      return `pattern ${reader.readExactInt(0, 255, 'xmField.pattern')} header size`;
    case 6:
      return `pattern ${reader.readExactInt(0, 255, 'xmField.pattern')} rows`;
    case 7:
      return `instrument ${reader.readExactInt(1, 255, 'xmField.instrument')} header size`;
    case 8:
      return `instrument ${reader.readExactInt(1, 255, 'xmField.instrument')} samples`;
    default:
      throw new ProjectionDecodeFailure(`invalid XmField tag ${String(tag)}`);
  }
}

function decodeSimpleRefusal<F extends string>(
  reader: BinaryReader,
  fields: readonly F[],
  label: string,
): { readonly kind: 'invalidHeader'; readonly field: F } | { readonly kind: 'truncated'; readonly what: FilePart } {
  const kindTag = reader.readU8(`${label}.kind`);
  if (kindTag === 0) {
    return { kind: 'invalidHeader', field: fromClosedTag(fields, reader.readU8(`${label}.field`), label) };
  }
  if (kindTag === 1) {
    return { kind: 'truncated', what: decodeFilePart(reader) };
  }
  throw new ProjectionDecodeFailure(`invalid ${label} refusal tag ${String(kindTag)}`);
}

function decodeModuleErrorBody(reader: BinaryReader): ModuleError {
  const kindTag = reader.readU8('moduleError.kind');
  if (kindTag === 0) {
    return {
      kind: 'tooLarge',
      bytes: reader.readExactInt(MODULE_MAX_BYTES + 1, Number.MAX_SAFE_INTEGER, 'moduleError.bytes'),
    };
  }
  if (kindTag === 1) {
    return { kind: 'unknownFormat' };
  }
  if (kindTag !== 2) {
    throw new ProjectionDecodeFailure(`invalid ModuleError tag ${String(kindTag)}`);
  }
  const fmtTag = reader.readU8('refusal.format');
  switch (fmtTag) {
    case 0: {
      const xmTag = reader.readU8('xmRefusal.kind');
      let reason: XmRefusal;
      if (xmTag === 0) {
        reason = {
          kind: 'oldVersion',
          version: reader.readExactInt(0, 0x0103, 'xmRefusal.version'),
        };
      } else if (xmTag === 1) {
        reason = { kind: 'invalidHeader', field: decodeXmField(reader) };
      } else if (xmTag === 2) {
        reason = { kind: 'truncated', what: decodeFilePart(reader) };
      } else {
        throw new ProjectionDecodeFailure(`invalid XmRefusal tag ${String(xmTag)}`);
      }
      return { kind: 'refused', format: 'xm', reason };
    }
    case 1:
      return { kind: 'refused', format: 's3m', reason: decodeSimpleRefusal(reader, S3M_FIELDS, 's3mRefusal') };
    case 2:
      return { kind: 'refused', format: 'mtm', reason: decodeSimpleRefusal(reader, MTM_FIELDS, 'mtmRefusal') };
    case 3:
      return { kind: 'refused', format: '669', reason: decodeSimpleRefusal(reader, SIX69_FIELDS, 'six69Refusal') };
    case 4:
      return { kind: 'refused', format: 'stm', reason: decodeSimpleRefusal(reader, STM_FIELDS, 'stmRefusal') };
    case 5:
      return { kind: 'refused', format: 'ult', reason: decodeSimpleRefusal(reader, ULT_FIELDS, 'ultRefusal') };
    case 6:
      return { kind: 'refused', format: 'far', reason: decodeSimpleRefusal(reader, FAR_FIELDS, 'farRefusal') };
    case 7:
      return { kind: 'refused', format: 'mod', reason: decodeSimpleRefusal(reader, MOD_FIELDS, 'modRefusal') };
    case 8:
      return { kind: 'refused', format: 'it', reason: decodeSimpleRefusal(reader, IT_FIELDS, 'itRefusal') };
    default:
      throw new ProjectionDecodeFailure(`invalid FormatRefusal tag ${String(fmtTag)}`);
  }
}

export function formatFromShippedTag(tag: number): ReadFormat | undefined {
  return MODULE_FORMATS[tag];
}

function framed<T>(bytes: Uint8Array, magic: Uint8Array, body: (reader: BinaryReader) => T): T {
  const reader = new BinaryReader(bytes);
  reader.expectMagic(magic);
  const decoded = body(reader);
  reader.finish();
  return decoded;
}

export function decodeShippedParsed(bytes: Uint8Array): Parsed {
  return framed(bytes, MAGIC_PARSED, (reader) => {
    const module = decodeModuleBody(reader);
    const warnings = reader.readVec('warnings', () => decodeParseWarning(reader));
    return { module, warnings };
  });
}

export function decodeShippedModuleError(bytes: Uint8Array): ModuleError {
  return framed(bytes, MAGIC_ERROR, decodeModuleErrorBody);
}

export function decodeShippedCellWords(bytes: Uint8Array): CellWords {
  return framed(bytes, MAGIC_CELL_WORDS, (reader) => {
    const notes = Array.from({ length: 256 }, () => reader.readStr('cellWords.note'));
    const instruments = Array.from({ length: 256 }, () => reader.readStr('cellWords.instrument'));
    const volumes = Array.from({ length: 256 }, () => reader.readStr('cellWords.volume'));
    const keyCount = reader.readU32('cellWords.effectKeys.len');
    const effectKeys = new Uint16Array(new ArrayBuffer(keyCount * 2));
    for (let i = 0; i < keyCount; i++) effectKeys[i] = reader.readU16('cellWords.effectKey');
    const effectWords = Array.from({ length: keyCount }, () => reader.readStr('cellWords.effectWord'));
    return { notes, instruments, volumes, effectKeys, effectWords };
  });
}

export function decodeShippedPassFacts(bytes: Uint8Array): PassFacts {
  return framed(bytes, MAGIC_PASS, (reader) => {
    const sampleRate = reader.readF64('pass.sampleRate');
    const frames = reader.readF64('pass.frames');
    const seconds = reader.readF64('pass.seconds');
    const rowsLen = reader.readU32('pass.rows.len');
    const ordersLen = reader.readU32('pass.orders.len');
    const snapsLen = reader.readU32('pass.snapshotFrames.len');
    const startsLen = reader.readU32('pass.orderStarts.len');
    const rows = reader.readOwnedFloat64Array(rowsLen, 'pass.rows');
    const orders = reader.readOwnedFloat64Array(ordersLen, 'pass.orders');
    const snapshotFrames = reader.readOwnedFloat64Array(snapsLen, 'pass.snapshotFrames');
    const orderStarts = Array.from({ length: startsLen }, () => {
      const value = reader.readF64('pass.orderStarts');
      return Number.isNaN(value) ? undefined : value;
    });
    return { sampleRate, frames, seconds, orderStarts, rows, orders, snapshotFrames };
  });
}
