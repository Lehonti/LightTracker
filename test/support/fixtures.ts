import fc from 'fast-check';
import { SHOWCASE_XM, showcaseMusic, showcaseParsed, type ShowcaseXmName } from './showcase-modules.ts';
import type { Module, ModuleError } from '../../web/src/lib/module.ts';
import type { AudioError, Failure, FileFailure } from '../../web/src/lib/app/failure.ts';
import { entryId, type Entry, type EntryInfo } from '../../web/src/lib/playlist/playlist.ts';

type NonEmpty<T> = readonly [T, ...T[]];
type ByKind<T extends { readonly kind: string }> = { readonly [K in T['kind']]: NonEmpty<Extract<T, { readonly kind: K }>> };

function nonEmpty<T>(items: readonly T[]): NonEmpty<T> {
  const [first, ...rest] = items;
  if (first === undefined) throw new Error('a fixture list that must hold an example is empty');
  return [first, ...rest];
}

const AUDIO_ERRORS = {
  noWebAudio: [{ kind: 'noWebAudio' }],
  noWorklet: [{ kind: 'noWorklet' }],
  workletFailed: [{ kind: 'workletFailed', reason: 'NotSupportedError' }, { kind: 'workletFailed', reason: '' }],
} satisfies ByKind<AudioError>;

const MODULE_ERRORS = {
  tooLarge: [{ kind: 'tooLarge', bytes: 64 * 1024 * 1024 + 1 }],
  unknownFormat: [{ kind: 'unknownFormat' }],
  refused: [
    { kind: 'refused', format: 'xm', reason: { kind: 'oldVersion', version: 0x0103 } },
    { kind: 'refused', format: 'xm', reason: { kind: 'invalidHeader', field: 'channels' } },
    { kind: 'refused', format: 'xm', reason: { kind: 'invalidHeader', field: 'song length' } },
    { kind: 'refused', format: 'xm', reason: { kind: 'truncated', what: 'the header' } },
    { kind: 'refused', format: 'xm', reason: { kind: 'truncated', what: 'instrument 3 sample 1' } },
    { kind: 'refused', format: 's3m', reason: { kind: 'invalidHeader', field: 'orders' } },
    { kind: 'refused', format: 's3m', reason: { kind: 'truncated', what: 'pattern 3' } },
  ],
} satisfies ByKind<ModuleError>;

export const EVERY_AUDIO_ERROR: readonly AudioError[] = Object.values(AUDIO_ERRORS).flat();
export const EVERY_MODULE_ERROR: readonly ModuleError[] = Object.values(MODULE_ERRORS).flat();

const FAILURES = {
  unreadable: [{ kind: 'unreadable' }],
  notKept: [{ kind: 'notKept' }],
  engineUnavailable: [{ kind: 'engineUnavailable' }],
  silent: nonEmpty(EVERY_AUDIO_ERROR.map((error) => ({ kind: 'silent', error }) as const)),
  format: nonEmpty(EVERY_MODULE_ERROR.map((error) => ({ kind: 'format', error }) as const)),
} satisfies ByKind<Failure>;

export const EVERY_FAILURE: readonly Failure[] = Object.values(FAILURES).flat();
export const EVERY_FILE_FAILURE: readonly FileFailure[] = EVERY_FAILURE.filter((failure) => failure.kind !== 'silent');

export function entryOf(id: number, info: EntryInfo): Entry {
  return { id: entryId(id), name: `song ${id}.xm`, path: `music/song ${id}.xm`, bytes: 1024 * id, info };
}

export type ShowcaseXmFixture = ShowcaseXmName;

export function showcaseModuleOf(name: ShowcaseXmFixture): Module {
  return showcaseParsed(name);
}

export function showcaseAudio(name: ShowcaseXmFixture, seconds: number, sampleRate: number): { readonly left: Float32Array; readonly right: Float32Array } {
  return showcaseMusic(name, seconds, sampleRate);
}

// Custom toString prevents fast-check from dumping raw module bytes in counterexamples.
export interface Labeled<T> {
  readonly label: string;
  readonly value: T;
  readonly [fc.toStringMethod]: () => string;
}

export function labeled<T>(label: string, value: T): Labeled<T> {
  return { label, value, [fc.toStringMethod]: () => label };
}

// Uniform 1/1000 steps; fc.double samples bit patterns evenly (~91% of [0, 1] lands within 1e-6 of 0).
export function evenly(min: number, max: number): fc.Arbitrary<number> {
  return fc.integer({ min: Math.round(min * 1000), max: Math.round(max * 1000) }).map((thousandths) => thousandths / 1000);
}

export function showcaseModules(): readonly Labeled<Module>[] {
  return SHOWCASE_XM.map((name) => labeled(name, showcaseParsed(name)));
}
