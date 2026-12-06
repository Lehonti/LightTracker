import type { ModuleFormat } from './module.ts';

export const FORMAT_NAMES = {
  xm: 'FastTracker 2',
  s3m: 'Scream Tracker 3',
  mtm: 'MultiTracker',
  '669': 'Composer 669',
  stm: 'Scream Tracker 2',
  ult: 'UltraTracker',
  far: 'Farandole Composer',
  mod: 'ProTracker',
  it: 'Impulse Tracker',
} as const satisfies Record<ModuleFormat, string>;

/** Formats in signature-detection order. */
export const READ_FORMATS = [
  'xm',
  's3m',
  'mtm',
  'stm',
  'ult',
  'far',
  'it',
  // ProTracker signature is at byte 1080 (after formats with header magic at byte 0).
  'mod',
  // Composer 669 has only a 2-byte signature + header heuristics; check last.
  '669',
] as const satisfies readonly ModuleFormat[];
export type ReadFormat = (typeof READ_FORMATS)[number];

export const FILE_TYPES = {
  xm: { extension: '.xm', mediaTypes: ['audio/x-xm', 'audio/xm'] },
  s3m: { extension: '.s3m', mediaTypes: ['audio/x-s3m', 'audio/s3m'] },
  // Systems also tag MTM/ULT as audio/x-mod; keep audio/x-mod exclusive to ProTracker.
  mtm: { extension: '.mtm', mediaTypes: ['audio/x-mtm'] },
  stm: { extension: '.stm', mediaTypes: ['audio/x-stm'] },
  ult: { extension: '.ult', mediaTypes: ['audio/x-ult'] },
  far: { extension: '.far', mediaTypes: ['audio/x-far'] },
  it: { extension: '.it', mediaTypes: ['audio/x-it'] },
  mod: { extension: '.mod', mediaTypes: ['audio/x-mod', 'audio/mod'] },
  '669': { extension: '.669', mediaTypes: ['audio/x-669'] },
} as const satisfies Record<ReadFormat, { readonly extension: string; readonly mediaTypes: readonly [string, ...string[]] }>;

function listed(items: readonly string[]): string {
  const last = items.at(-1) ?? '';
  return items.length < 2 ? last : `${items.slice(0, -1).join(', ')} and ${last}`;
}

export const READ_TRACKERS_WORDS = listed(READ_FORMATS.map((format) => FORMAT_NAMES[format]));

export const READ_FORMATS_WORDS = listed(READ_FORMATS.map((format) => `${FORMAT_NAMES[format]} (${FILE_TYPES[format].extension})`));

export const MODULE_EXTENSIONS: readonly string[] = READ_FORMATS.map((format) => FILE_TYPES[format].extension);

export const FILE_INPUT_ACCEPT = READ_FORMATS.flatMap((format) => [FILE_TYPES[format].extension, ...FILE_TYPES[format].mediaTypes]).join(',');
