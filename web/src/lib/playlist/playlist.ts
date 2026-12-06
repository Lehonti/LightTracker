import type { FileFailure } from '../app/failure.ts';
import { shuffled } from './random.ts';

declare const entryBrand: unique symbol;
/** Monotonic positive safe integer minted by caller; never reused. */
export type EntryId = number & { readonly [entryBrand]: 'EntryId' };

/** Throws if value is not a positive safe integer. */
export function entryId(value: number): EntryId {
  if (!Number.isSafeInteger(value) || value <= 0) throw new Error(`an entry id is a positive safe integer, not ${value}`);
  return value as EntryId;
}

export type EntryInfo =
  | { readonly kind: 'pending' }
  | { readonly kind: 'ready'; readonly title: string; readonly channels: number; readonly seconds: number }
  | { readonly kind: 'failed'; readonly failure: FileFailure };

export interface Entry {
  readonly id: EntryId;
  readonly name: string;
  readonly path: string;
  readonly bytes: number;
  readonly info: EntryInfo;
}

export const REPEATS = ['off', 'all', 'one'] as const;
export type Repeat = (typeof REPEATS)[number];

export interface Playlist {
  /** Display order. */
  readonly entries: readonly Entry[];
  /** Must belong to entries, or undefined. */
  readonly current: EntryId | undefined;
  readonly repeat: Repeat;
  /** Permutation of entry IDs when shuffle is on, or undefined. */
  readonly shuffle: readonly EntryId[] | undefined;
}

export const EMPTY_PLAYLIST: Playlist = { entries: [], current: undefined, repeat: 'off', shuffle: undefined };

export type Cause = 'user' | 'end';

const REPLAYS: Readonly<Record<Cause, Readonly<Record<Repeat, boolean>>>> = {
  user: { off: false, all: false, one: false },
  end: { off: false, all: false, one: true },
};

const WRAPS: Readonly<Record<Repeat, boolean>> = { off: false, all: true, one: false };

function positionOf(order: readonly EntryId[], id: EntryId): number {
  const position = order.indexOf(id);
  if (position === -1) throw new Error(`entry ${id} is missing from the play order`);
  return position;
}

export function holds(list: Playlist, id: EntryId): boolean {
  return list.entries.some((entry) => entry.id === id);
}

// Inserts added IDs after current via one seeded shuffle while keeping upcoming IDs in relative order.
function joined(order: readonly EntryId[], current: EntryId | undefined, added: readonly EntryId[], seed: number): readonly EntryId[] {
  if (added.length === 0) return order;
  const start = current === undefined ? 0 : positionOf(order, current) + 1;
  const fresh = new Set(added);
  const result = order.slice(0, start);
  let upcoming = start;
  for (const id of shuffled([...order.slice(start), ...added], seed)) {
    if (fresh.has(id)) {
      result.push(id);
    } else {
      const next = order[upcoming++];
      if (next === undefined) throw new Error('upcoming shuffle cursor exceeded order length');
      result.push(next);
    }
  }
  return result;
}

/** Throws on duplicate IDs; while shuffled, inserts new IDs at seeded slots after current. */
export function append(list: Playlist, entries: readonly Entry[], seed: number): Playlist {
  const ids = new Set(list.entries.map((entry) => entry.id));
  for (const { id } of entries) {
    if (ids.has(id)) throw new Error(`entry ${id} is already in the playlist`);
    ids.add(id);
  }
  // Spell out every Playlist field here and in remove() so adding a field forces an explicit decision.
  return {
    entries: [...list.entries, ...entries],
    current: list.current,
    repeat: list.repeat,
    shuffle: list.shuffle === undefined ? undefined : joined(list.shuffle, list.current, entries.map((entry) => entry.id), seed),
  };
}

/** Ignores unknown IDs; clears current if removed. */
export function remove(list: Playlist, ids: readonly EntryId[]): Playlist {
  const gone = new Set(ids);
  return {
    entries: list.entries.filter((entry) => !gone.has(entry.id)),
    current: list.current !== undefined && gone.has(list.current) ? undefined : list.current,
    repeat: list.repeat,
    shuffle: list.shuffle?.filter((id) => !gone.has(id)),
  };
}

/** Clamps toIndex to display-order bounds; throws if toIndex is not an integer; ignores unknown IDs. */
export function move(list: Playlist, id: EntryId, toIndex: number): Playlist {
  if (!Number.isInteger(toIndex)) throw new Error(`a playlist index is an integer, not ${toIndex}`);
  const moving = list.entries.find((entry) => entry.id === id);
  if (moving === undefined) return list;
  const others = list.entries.filter((entry) => entry.id !== id);
  return { ...list, entries: others.toSpliced(Math.min(Math.max(toIndex, 0), others.length), 0, moving) };
}

/** Throws if id is not in the playlist. */
export function select(list: Playlist, id: EntryId): Playlist {
  if (!holds(list, id)) throw new Error(`entry ${id} is not in the playlist`);
  return { ...list, current: id };
}

/** Ignores unknown IDs. */
export function withInfo(list: Playlist, id: EntryId, info: EntryInfo): Playlist {
  if (!holds(list, id)) return list;
  return { ...list, entries: list.entries.map((entry) => (entry.id === id ? { ...entry, info } : entry)) };
}

export function withRepeat(list: Playlist, repeat: Repeat): Playlist {
  return { ...list, repeat };
}

/** When turning on (or reshuffling), pins current first and shuffles remaining entries by seed. */
export function withShuffle(list: Playlist, on: boolean, seed: number): Playlist {
  if (!on) return { ...list, shuffle: undefined };
  const { current } = list;
  const rest = shuffled(list.entries.map((entry) => entry.id).filter((id) => id !== current), seed);
  return { ...list, shuffle: current === undefined ? rest : [current, ...rest] };
}

/** Next (1) or previous (-1) ID in play order; repeat 'one' replays on 'end', 'all' wraps, unset current starts at either end. */
export function following(list: Playlist, step: 1 | -1, cause: Cause): EntryId | undefined {
  if (REPLAYS[cause][list.repeat]) return list.current;
  const order = list.shuffle ?? list.entries.map((entry) => entry.id);
  const first = step === 1 ? order[0] : order.at(-1);
  if (list.current === undefined) return first;
  const next = positionOf(order, list.current) + step;
  if (next < 0 || next >= order.length) return WRAPS[list.repeat] ? first : undefined;
  return order[next];
}
