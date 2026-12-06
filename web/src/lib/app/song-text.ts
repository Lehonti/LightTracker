import { FORMAT_NAMES } from '../formats.ts';
import { songTitle, type CellWords, type Module, type ParseWarning } from '../module.ts';
import { warningDetails } from './words.ts';

interface NamedInstrument {
  readonly number: string;
  readonly name: string;
  readonly samples: readonly string[];
}

interface SongText {
  readonly title: string;
  readonly origin: string;
  readonly message: readonly string[];
  readonly instruments: readonly NamedInstrument[];
  readonly notes: readonly string[];
}

/** Trims trailing blank instrument slots and omits sample names matching their instrument. */
export function songText(module: Module, words: CellWords, warnings: readonly ParseWarning[], file: string): SongText {
  const instruments = module.instruments.map((instrument, index) => ({
    number: words.instruments[index + 1] ?? String(index + 1),
    name: instrument.name,
    samples: instrument.samples.map((sample) => sample.name).filter((name) => name.trim() !== '' && name !== instrument.name),
  }));
  const last = instruments.findLastIndex((instrument) => instrument.name.trim() !== '' || instrument.samples.length > 0);
  const format = FORMAT_NAMES[module.format];
  const tracker = module.tracker.trim();
  return {
    title: songTitle(module.title, file),
    origin: tracker === '' || tracker === format ? `${format} module` : `${format} module, saved by ${tracker}`,
    message: module.message ?? [],
    instruments: instruments.slice(0, last + 1),
    notes: warningDetails(warnings),
  };
}
