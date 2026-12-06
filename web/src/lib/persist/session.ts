import {
  MOD_FILTERS,
  DEFAULT_MOD_FILTER,
  DEFAULT_INTERPOLATION,
  DEFAULT_PLAY_AS,
  INTERPOLATION_MODES,
  PLAY_AS_MODES,
  STEREO_SEPARATION,
  type ModFilter,
  type InterpolationMode,
  type PlayAs,
} from '../engine/protocol.ts';
import { MAX_IMPORT_FILES } from '../import/plan.ts';
import { entryId, REPEATS, type Entry, type Playlist } from '../playlist/playlist.ts';
import { err, ok, type Result } from '../result.ts';

// Bump only on breaking changes; additive fields remain optional so older records still load.
const SESSION_VERSION = 1;

type StoredEntry = Omit<Entry, 'info'>;

export interface StoredSession extends Omit<Playlist, 'entries'> {
  readonly entries: readonly StoredEntry[];
  /** Seconds into the current song. */
  readonly position: number;
  /** 0..1. */
  readonly volume: number;
  /** Stereo separation %, within STEREO_SEPARATION bounds. */
  readonly stereoSeparation: number;
  readonly interpolation: InterpolationMode;
  readonly modFilter: ModFilter;
  readonly playAs: PlayAs;
  /** 0-based subsong index. */
  readonly subsong: number;
}

export type SessionProblem =
  | { readonly kind: 'notASession' }
  | { readonly kind: 'otherVersion'; readonly version: unknown }
  | { readonly kind: 'invalidField'; readonly field: SessionField };

type SessionField = 'entries' | 'entry id' | 'entry name' | 'entry path' | 'entry bytes' | 'duplicate entry id' | 'current' | 'repeat' | 'shuffle' | 'position' | 'volume' | 'stereo separation' | 'interpolation' | 'subsong' | 'MOD filter' | 'Play as';

/** Serializes to structured-clone-safe plain data (using null for absent optional fields). */
export function sessionRecord(session: StoredSession): Record<string, unknown> {
  return {
    version: SESSION_VERSION,
    entries: session.entries.map((entry) => ({ id: entry.id, name: entry.name, path: entry.path, bytes: entry.bytes })),
    current: session.current ?? null,
    repeat: session.repeat,
    shuffle: session.shuffle === undefined ? null : [...session.shuffle],
    position: session.position,
    volume: session.volume,
    stereoSeparation: session.stereoSeparation,
    interpolation: session.interpolation,
    subsong: session.subsong,
    modFilter: session.modFilter,
    playAs: session.playAs,
  };
}

function field(raw: object, name: string): unknown {
  return Reflect.get(raw, name);
}

function isId(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0;
}

function parseEntry(raw: unknown): Result<StoredEntry, SessionField> {
  if (typeof raw !== 'object' || raw === null) return err('entries');
  const id = field(raw, 'id');
  const name = field(raw, 'name');
  const path = field(raw, 'path');
  const bytes = field(raw, 'bytes');
  if (!isId(id)) return err('entry id');
  if (typeof name !== 'string' || name === '') return err('entry name');
  if (typeof path !== 'string' || path === '') return err('entry path');
  if (typeof bytes !== 'number' || !Number.isSafeInteger(bytes) || bytes < 0) return err('entry bytes');
  return ok({ id: entryId(id), name, path, bytes });
}

/** Validates a stored record; missing additive fields default to neutral/default values, explicit null fails. */
export function parseSession(raw: unknown): Result<StoredSession, SessionProblem> {
  if (typeof raw !== 'object' || raw === null) return err({ kind: 'notASession' });
  const version = field(raw, 'version');
  if (version !== SESSION_VERSION) return err({ kind: 'otherVersion', version });
  const invalid = (name: SessionField): Result<never, SessionProblem> => err({ kind: 'invalidField', field: name });

  const rawEntries = field(raw, 'entries');
  if (!Array.isArray(rawEntries) || rawEntries.length > MAX_IMPORT_FILES) return invalid('entries');
  const entries: StoredEntry[] = [];
  const ids = new Set<number>();
  for (const rawEntry of rawEntries) {
    const entry = parseEntry(rawEntry);
    if (!entry.ok) return invalid(entry.error);
    if (ids.has(entry.value.id)) return invalid('duplicate entry id');
    ids.add(entry.value.id);
    entries.push(entry.value);
  }

  const current = field(raw, 'current');
  if (current !== null && !(isId(current) && ids.has(current))) return invalid('current');

  const repeat = REPEATS.find((candidate) => candidate === field(raw, 'repeat'));
  if (repeat === undefined) return invalid('repeat');

  const shuffle = field(raw, 'shuffle');
  if (shuffle !== null) {
    if (!Array.isArray(shuffle) || shuffle.length !== ids.size || new Set(shuffle).size !== ids.size) return invalid('shuffle');
    if (!shuffle.every((id) => isId(id) && ids.has(id))) return invalid('shuffle');
  }

  const position = field(raw, 'position');
  if (typeof position !== 'number' || !Number.isFinite(position) || position < 0) return invalid('position');
  const volume = field(raw, 'volume');
  if (typeof volume !== 'number' || !Number.isFinite(volume) || volume < 0 || volume > 1) return invalid('volume');
  // Absent defaults to neutral; explicit null must fail validation.
  const keptSeparation = field(raw, 'stereoSeparation');
  const stereoSeparation = keptSeparation === undefined ? STEREO_SEPARATION.neutral : keptSeparation;
  if (
    typeof stereoSeparation !== 'number' ||
    !Number.isFinite(stereoSeparation) ||
    stereoSeparation < STEREO_SEPARATION.least ||
    stereoSeparation > STEREO_SEPARATION.most
  ) {
    return invalid('stereo separation');
  }
  const optionalChoice = <T>(key: string, choices: readonly T[], fallback: T): T | undefined => {
    const kept = field(raw, key);
    return kept === undefined ? fallback : choices.find((item) => item === kept);
  };
  const interpolation = optionalChoice('interpolation', INTERPOLATION_MODES, DEFAULT_INTERPOLATION);
  if (interpolation === undefined) return invalid('interpolation');
  // Absent defaults to 0; explicit null must fail validation.
  const keptSubsong = field(raw, 'subsong');
  const subsong = keptSubsong === undefined ? 0 : keptSubsong;
  if (typeof subsong !== 'number' || !Number.isInteger(subsong) || subsong < 0) return invalid('subsong');
  const modFilter = optionalChoice('modFilter', MOD_FILTERS, DEFAULT_MOD_FILTER);
  if (modFilter === undefined) return invalid('MOD filter');
  const playAs = optionalChoice('playAs', PLAY_AS_MODES, DEFAULT_PLAY_AS);
  if (playAs === undefined) return invalid('Play as');

  return ok({
    entries,
    current: current === null ? undefined : entryId(current),
    repeat,
    // Elements validated as EntryIds above.
    shuffle: shuffle === null ? undefined : (shuffle as number[]).map(entryId),
    position,
    volume,
    stereoSeparation,
    interpolation,
    modFilter,
    playAs,
    subsong,
  });
}

/** Restores entries with info reset to 'pending' for re-inspection. */
export function restoredPlaylist({ entries, current, repeat, shuffle }: StoredSession): Playlist {
  return { entries: entries.map((entry) => ({ ...entry, info: { kind: 'pending' } })), current, repeat, shuffle };
}
