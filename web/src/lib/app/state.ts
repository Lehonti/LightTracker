import {
  clampStereoSeparation, DEFAULT_MOD_FILTER, DEFAULT_INTERPOLATION, DEFAULT_PLAY_AS, STEREO_SEPARATION,
  type ModFilter, type EngineView, type FromEngine, type InterpolationMode, type PlayAs, type PlaybackMode, type ToEngine,
} from '../engine/protocol.ts';
import { ARCHIVE_NAME, fileName, type ExportFailure, type ExportFile, type ExportReply, type Format, type SongNames } from '../export/job.ts';
import type { SongOutcome } from '../inspect.ts';
import {
  firstOrderOf, orderIndex, patternAt, rowsOf, songOrders,
  type CellWords, type Module, type OneOrMore, type Parsed, type ParseWarning, type SongTimeline,
} from '../module.ts';
import {
  append, EMPTY_PLAYLIST, following, holds, move, remove, select, withInfo, withRepeat, withShuffle,
  type Cause, type Entry, type EntryId, type EntryInfo, type Playlist, type Repeat,
} from '../playlist/playlist.ts';
import { unreachable } from '../result.ts';
import type { AudioError, FileFailure } from './failure.ts';

type Transport = 'cued' | 'playing' | 'paused' | 'ended';

export interface Song {
  readonly entry: EntryId;
  /** Monotonic load ID; engine reports with any other ID are stale. */
  readonly load: number;
  readonly module: Module;
  readonly warnings: readonly ParseWarning[];
  readonly timeline: SongTimeline;
  readonly words: CellWords;
  /** 0-based subsong index. */
  readonly subsong: number;
  readonly subsongs: number;
  /** Ascending, unique 0-based channel indices. */
  readonly muted: readonly number[];
  readonly solo: Solo | undefined;
  readonly transport: Transport;
  readonly view: EngineView;
}

interface ReadySong {
  readonly parsed: Parsed;
  readonly timeline: SongTimeline;
  readonly words: CellWords;
  readonly subsong: number;
  readonly subsongs: number;
  // Subsong 0 duration displayed in the playlist.
  readonly firstSeconds: number;
}

type Player =
  | { readonly kind: 'idle' }
  | {
      readonly kind: 'loading';
      readonly entry: EntryId;
      readonly load: number;
      readonly subsong: number;
      readonly then: 'play' | 'cue';
      readonly at: number;
      readonly cause: Cause;
      readonly skipped: number;
      // Tracks mode sent by fileRead; readOutcome buffers inspector results if read beats fileRead.
      readonly sentMode?: PlaybackMode;
      readonly pendingView?: EngineView;
      readonly readOutcome?: ReadySong;
    }
  | { readonly kind: 'failed'; readonly entry: EntryId; readonly failure: FileFailure }
  | { readonly kind: 'ready'; readonly song: Song };

interface Undo {
  readonly count: number;
  readonly before: Playlist;
}

type ExportChannels = 'all' | 'unmuted';

// Screen exports close on user track switch; selection exports survive track changes.
type ExportSubject =
  | {
      readonly from: 'screen';
      readonly entries: readonly [EntryId];
      readonly muted: readonly number[];
      readonly subsong: number;
    }
  | { readonly from: 'selection'; readonly entries: OneOrMore<EntryId> };

function oneOrMore<T>(items: readonly T[]): OneOrMore<T> | undefined {
  const [first, ...rest] = items;
  return first === undefined ? undefined : [first, ...rest];
}

interface RenderSong {
  readonly entry: EntryId;
  readonly weight: number;
}

/** Worker runs strictly while kind === 'rendering'; done is 0..1 within songs[song]. */
export type Export =
  | { readonly kind: 'idle' }
  | { readonly kind: 'choosing'; readonly subject: ExportSubject; readonly channels: ExportChannels }
  | { readonly kind: 'reading'; readonly subject: ExportSubject; readonly channels: ExportChannels; readonly job: number; readonly format: Format }
  | {
      readonly kind: 'rendering';
      readonly subject: ExportSubject;
      readonly channels: ExportChannels;
      readonly job: number;
      readonly format: Format;
      /** In subject order. */
      readonly songs: OneOrMore<RenderSong>;
      readonly missing: readonly EntryId[];
      readonly song: number;
      readonly done: number;
    }
  | { readonly kind: 'failed'; readonly subject: ExportSubject; readonly reason: ExportFailure };

interface Selection {
  readonly ids: readonly EntryId[];
  // Range-selection start; undefined if unset or removed from playlist.
  readonly anchor: EntryId | undefined;
}

export interface AppState {
  readonly playlist: Playlist;
  readonly player: Player;
  /** 0..1. */
  readonly volume: number;
  /** Stereo separation %, snapped to STEREO_SEPARATION_STEP within STEREO_SEPARATION bounds. */
  readonly stereoSeparation: number;
  readonly interpolation: InterpolationMode;
  readonly modFilter: ModFilter;
  readonly playAs: PlayAs;
  /** Set once audio output fails; songs still load as cued. */
  readonly audio: AudioError | undefined;
  readonly loads: number;
  readonly undo: Undo | undefined;
  readonly export: Export;
  readonly exports: number;
  /** Defined only while selecting; cleared when playlist becomes empty. */
  readonly selection: Selection | undefined;
}

export type Message =
  | { readonly kind: 'added'; readonly entries: readonly Entry[]; readonly seed: number }
  | { readonly kind: 'inspected'; readonly id: EntryId; readonly playAs: PlayAs; readonly info: EntryInfo }
  | { readonly kind: 'removed'; readonly ids: readonly EntryId[] }
  | { readonly kind: 'currentRemoved' }
  | { readonly kind: 'moved'; readonly id: EntryId; readonly to: number }
  | { readonly kind: 'undone' }
  | { readonly kind: 'repeatSet'; readonly repeat: Repeat }
  | { readonly kind: 'shuffleSet'; readonly on: boolean; readonly seed: number }
  /** subsong is 0-based (defaults to 0). */
  | { readonly kind: 'chosen'; readonly id: EntryId; readonly subsong?: number }
  | { readonly kind: 'cued'; readonly id: EntryId; readonly subsong?: number }
  | { readonly kind: 'fileRead'; readonly load: number; readonly bytes: Uint8Array<ArrayBuffer> }
  | { readonly kind: 'read'; readonly load: number; readonly outcome: SongOutcome }
  | { readonly kind: 'playToggled' }
  | { readonly kind: 'playRequested' }
  | { readonly kind: 'pauseRequested' }
  | { readonly kind: 'stopRequested' }
  | { readonly kind: 'nextRequested' }
  | { readonly kind: 'previousRequested' }
  | { readonly kind: 'seekRequested'; readonly seconds: number }
  | { readonly kind: 'seekedBy'; readonly seconds: number }
  | { readonly kind: 'orderChosen'; readonly order: number }
  /** 0-based subsong index. */
  | { readonly kind: 'subsongChosen'; readonly subsong: number }
  | { readonly kind: 'channelToggled'; readonly channel: number }
  /** Re-soloing the active solo channel restores prior mutes. */
  | { readonly kind: 'channelSoloed'; readonly channel: number }
  | { readonly kind: 'volumeSet'; readonly volume: number }
  | { readonly kind: 'stereoSeparationSet'; readonly percent: number }
  | { readonly kind: 'interpolationSet'; readonly mode: InterpolationMode }
  | { readonly kind: 'modFilterSet'; readonly model: ModFilter }
  | { readonly kind: 'playAsSet'; readonly mode: PlayAs }
  | { readonly kind: 'audio'; readonly message: FromEngine }
  | { readonly kind: 'audioFailed'; readonly error: AudioError }
  | {
      readonly kind: 'restored';
      readonly playlist: Playlist;
      readonly at: number;
      readonly volume: number;
      readonly stereoSeparation: number;
      readonly interpolation: InterpolationMode;
      readonly modFilter: ModFilter;
      readonly playAs: PlayAs;
      /** 0-based subsong index. */
      readonly subsong: number;
    }
  | { readonly kind: 'exportOpened' }
  | { readonly kind: 'exportChannelsSet'; readonly channels: ExportChannels }
  | { readonly kind: 'exportChosen'; readonly format: Format }
  /** Matches subject.entries order; undefined marks an unreadable file. */
  | { readonly kind: 'exportFilesRead'; readonly job: number; readonly files: readonly (Blob | undefined)[] }
  | ExportReply
  | { readonly kind: 'exportCanceled' }
  | { readonly kind: 'selectionStarted' }
  | { readonly kind: 'selectionToggled'; readonly id: EntryId }
  | { readonly kind: 'selectionRanged'; readonly id: EntryId }
  | { readonly kind: 'allSelected' }
  | { readonly kind: 'noneSelected' }
  | { readonly kind: 'selectionEnded' }
  | { readonly kind: 'selectedRemoved' };

export type Effect =
  | { readonly kind: 'post'; readonly message: ToEngine }
  /** Must only be emitted in response to a user gesture (browser autoplay policy). */
  | { readonly kind: 'wake' }
  | { readonly kind: 'read'; readonly entry: EntryId; readonly load: number; readonly subsong: number; readonly playAs: PlayAs }
  | { readonly kind: 'inspect'; readonly ids: readonly EntryId[]; readonly playAs: PlayAs }
  | { readonly kind: 'volume'; readonly volume: number }
  | { readonly kind: 'stereoSeparation'; readonly percent: number }
  | { readonly kind: 'interpolation'; readonly mode: InterpolationMode }
  | { readonly kind: 'modFilter'; readonly model: ModFilter }
  | { readonly kind: 'exportRead'; readonly job: number; readonly entries: readonly EntryId[] }
  | {
      readonly kind: 'exportStart';
      readonly job: number;
      readonly songs: readonly ExportFile[];
      readonly format: Format;
      readonly interpolation: InterpolationMode;
      readonly modFilter: ModFilter;
      readonly playAs: PlayAs;
    }
  | { readonly kind: 'exportCancel' }
  | { readonly kind: 'exportSave'; readonly file: Blob; readonly name: string; readonly songs: number; readonly unread: readonly string[] };

interface Step {
  readonly state: AppState;
  readonly effects: readonly Effect[];
}

/** Quantization step in percent; state.stereoSeparation always snaps to this grid. */
export const STEREO_SEPARATION_STEP = 20;

// Ties round up, matching <input type="range"> stepping.
function separationOnGrid(percent: number): number {
  const { least } = STEREO_SEPARATION;
  const steps = Math.floor((clampStereoSeparation(percent) - least) / STEREO_SEPARATION_STEP + 0.5);
  return clampStereoSeparation(least + steps * STEREO_SEPARATION_STEP);
}

// Previous seeks to 0 instead of switching tracks when past this threshold.
const RESTART_SECONDS = 3;

const NO_EXPORT: Export = { kind: 'idle' };

export const INITIAL: AppState = {
  playlist: EMPTY_PLAYLIST,
  player: { kind: 'idle' },
  volume: 1,
  stereoSeparation: STEREO_SEPARATION.neutral,
  interpolation: DEFAULT_INTERPOLATION,
  modFilter: DEFAULT_MOD_FILTER,
  playAs: DEFAULT_PLAY_AS,
  audio: undefined,
  loads: 0,
  undo: undefined,
  export: NO_EXPORT,
  exports: 0,
  selection: undefined,
};

const post = (message: ToEngine): Effect => ({ kind: 'post', message });
const still = (state: AppState): Step => ({ state, effects: [] });

const MODE_FOR: Readonly<Record<Repeat, PlaybackMode>> = { off: 'pass', all: 'pass', one: 'loop' };

function startView(module: Module, timeline: SongTimeline): EngineView {
  const order = firstOrderOf(timeline);
  return {
    order, pattern: patternAt(module, order) ?? 0, row: 0, rows: rowsOf(module, order), tick: 0,
    speed: module.defaultSpeed, tempo: module.defaultTempo, globalVolume: module.globalVolume, frames: 0, seconds: 0, ended: false, loopCount: 0, channels: [],
  };
}

/** Seconds into the loaded song, or 0 if not ready. */
export function positionOf(player: Player): number {
  return player.kind === 'ready' ? player.song.view.seconds : 0;
}

function isPlaying(player: Player): boolean {
  return player.kind === 'ready' && player.song.transport === 'playing';
}

function load(state: AppState, id: EntryId, wanted: 'play' | 'cue', at: number, cause: Cause, skipped: number, subsong: number): Step {
  const then = state.audio === undefined ? wanted : 'cue';
  const loadId = state.loads + 1;
  const stop = isPlaying(state.player) ? [post({ kind: 'pause' })] : [];
  return {
    state: {
      ...state,
      playlist: select(state.playlist, id),
      player: { kind: 'loading', entry: id, load: loadId, subsong, then, at, cause, skipped },
      loads: loadId,
    },
    effects: [...(then === 'play' && cause === 'user' ? [{ kind: 'wake' } as const] : []), ...stop, { kind: 'read', entry: id, load: loadId, subsong, playAs: state.playAs }],
  };
}

function withSong(state: AppState, song: Song): AppState {
  return { ...state, player: { kind: 'ready', song } };
}

function play(state: AppState): Step {
  if (state.audio !== undefined) return still(state);
  const player = state.player;
  if (player.kind === 'ready') {
    if (player.song.transport === 'playing') return still(state);
    const rewind = player.song.transport === 'ended' ? [post({ kind: 'seekTime', seconds: 0 })] : [];
    return {
      state: withSong(state, { ...player.song, transport: 'playing' }),
      effects: [{ kind: 'wake' }, ...rewind, post({ kind: 'play' })],
    };
  }
  if (player.kind === 'loading') {
    return player.then === 'play' ? still(state) : { state: { ...state, player: { ...player, then: 'play' } }, effects: [{ kind: 'wake' }] };
  }
  const id = state.playlist.current ?? following(state.playlist, 1, 'user');
  return id === undefined ? still(state) : load(state, id, 'play', 0, 'user', 0, 0);
}

function pause(state: AppState): Step {
  const player = state.player;
  if (player.kind === 'loading') return still({ ...state, player: { ...player, then: 'cue' } });
  if (player.kind !== 'ready' || player.song.transport !== 'playing') return still(state);
  return { state: withSong(state, { ...player.song, transport: 'paused' }), effects: [post({ kind: 'pause' })] };
}

function seek(state: AppState, seconds: number): Step {
  const player = state.player;
  if (player.kind !== 'ready') return still(state);
  const to = Math.min(Math.max(seconds, 0), player.song.timeline.seconds);
  const transport = player.song.transport === 'ended' ? 'paused' : player.song.transport;
  return { state: withSong(state, { ...player.song, transport }), effects: [post({ kind: 'seekTime', seconds: to })] };
}

function advance(from: Step, skipped: number): Step {
  const next = following(from.state.playlist, 1, 'end');
  if (next === undefined) return from;
  // Repeat-one replays the same subsong; switching entries starts at subsong 0.
  const player = from.state.player;
  const subsong = player.kind === 'ready' && player.song.entry === next ? player.song.subsong : 0;
  return then(from, (state) => load(state, next, 'play', 0, 'end', skipped, subsong));
}

type LoadingPlayer = Extract<Player, { readonly kind: 'loading' }>;

function failLoad(state: AppState, player: LoadingPlayer, failure: FileFailure): Step {
  const failed: AppState = {
    ...state,
    playlist: withInfo(state.playlist, player.entry, { kind: 'failed', failure }),
    player: { kind: 'failed', entry: player.entry, failure },
  };
  const skipOn =
    failure.kind !== 'engineUnavailable' &&
    player.cause === 'end' &&
    player.skipped + 1 < state.playlist.entries.length;
  return skipOn ? advance(still(failed), player.skipped + 1) : still(failed);
}

function finishReady(state: AppState, player: LoadingPlayer, ready: ReadySong, leadingEffects: readonly Effect[]): Step {
  const { parsed, timeline, words, subsong, subsongs, firstSeconds } = ready;
  const module = parsed.module;
  const then = state.audio === undefined ? player.then : 'cue';
  const song: Song = {
    entry: player.entry,
    load: player.load,
    module,
    warnings: parsed.warnings,
    timeline,
    words,
    subsong,
    subsongs,
    muted: [],
    solo: undefined,
    transport: then === 'play' ? 'playing' : 'cued',
    view: player.pendingView ?? startView(module, timeline),
  };
  const info: EntryInfo = { kind: 'ready', title: module.title, channels: module.channels, seconds: firstSeconds };
  return {
    state: { ...withSong(state, song), playlist: withInfo(state.playlist, player.entry, info) },
    effects: [
      ...leadingEffects,
      ...(player.at > 0 ? [post({ kind: 'seekTime', seconds: Math.min(player.at, timeline.seconds) })] : []),
      ...(then === 'play' ? [post({ kind: 'play' })] : []),
    ],
  };
}

function fromEngine(state: AppState, message: FromEngine): Step {
  const player = state.player;
  if (player.kind === 'loading' && message.id === player.load) {
    switch (message.kind) {
      case 'loaded':
      case 'view':
        return still({ ...state, player: { ...player, pendingView: message.view } });
      case 'refused':
        return failLoad(state, player, { kind: 'format', error: message.error });
      case 'ended':
        return still(state);
      default:
        return unreachable(message);
    }
  }
  if (player.kind !== 'ready' || message.id !== player.song.load) return still(state);
  const song = player.song;
  switch (message.kind) {
    case 'loaded':
    case 'view':
      return still(withSong(state, { ...song, view: message.view }));
    case 'ended': {
      const ended = { state: withSong(state, { ...song, view: message.view, transport: 'ended' as const }), effects: [] };
      return advance(ended, 0);
    }
    case 'refused': {
      const failure: FileFailure = { kind: 'format', error: message.error };
      return still({
        ...state,
        playlist: withInfo(state.playlist, song.entry, { kind: 'failed', failure }),
        player: { kind: 'failed', entry: song.entry, failure },
      });
    }
    default:
      return unreachable(message);
  }
}

function fileRead(state: AppState, loadId: number, bytes: Uint8Array<ArrayBuffer>): Step {
  const player = state.player;
  if (player.kind !== 'loading' || player.load !== loadId || player.sentMode !== undefined) return still(state);
  const mode = MODE_FOR[state.playlist.repeat];
  const loadEffect = post({ kind: 'load', id: player.load, bytes, mode, song: player.subsong, playAs: state.playAs });
  if (player.readOutcome !== undefined) return finishReady(state, player, player.readOutcome, [loadEffect]);
  return { state: { ...state, player: { ...player, sentMode: mode } }, effects: [loadEffect] };
}

function read(state: AppState, loadId: number, outcome: SongOutcome): Step {
  const player = state.player;
  if (player.kind !== 'loading' || player.load !== loadId) return still(state);
  if (!outcome.ok) return failLoad(state, player, outcome.error);
  if (player.readOutcome !== undefined) return still(state);
  if (player.sentMode === undefined) {
    return still({ ...state, player: { ...player, readOutcome: outcome.value } });
  }
  const mode = MODE_FOR[state.playlist.repeat];
  const reconcileMode = player.sentMode === mode ? [] : [post({ kind: 'mode', mode })];
  return finishReady(state, player, outcome.value, reconcileMode);
}

function letGo(state: AppState): Step {
  const held =
    state.player.kind === 'idle'
      ? undefined
      : state.player.kind === 'ready'
        ? state.player.song.entry
        : state.player.entry;
  const player: Step =
    held === undefined || holds(state.playlist, held)
      ? still(state)
      : { state: { ...state, player: { kind: 'idle' } }, effects: isPlaying(state.player) ? [post({ kind: 'pause' })] : [] };
  const subject = subjectOf(state.export);
  return subject === undefined || subject.entries.every((entry) => holds(state.playlist, entry)) ? player : then(player, closeExport);
}

function subjectOf(exporting: Export): ExportSubject | undefined {
  return exporting.kind === 'idle' ? undefined : exporting.subject;
}

function then(step: Step, next: (state: AppState) => Step): Step {
  const after = next(step.state);
  return { state: after.state, effects: [...step.effects, ...after.effects] };
}

function closeExport(state: AppState): Step {
  return { state: { ...state, export: NO_EXPORT }, effects: state.export.kind === 'rendering' ? [{ kind: 'exportCancel' }] : [] };
}

// Screen export closes on user track switch; selection exports and auto-advance stay open.
function choose(state: AppState, id: EntryId, wanted: 'play' | 'cue', subsong = 0): Step {
  const step = load(state, id, wanted, 0, 'user', 0, subsong);
  const subject = subjectOf(state.export);
  return subject?.from !== 'screen' || subject.entries.includes(id) ? step : then(step, closeExport);
}

/** Non-empty selection takes precedence over the ready screen song. */
export function exportSubjectOf(state: AppState): ExportSubject | undefined {
  const selected = oneOrMore(state.selection?.ids ?? []);
  if (selected !== undefined) return { from: 'selection', entries: selected };
  if (state.player.kind !== 'ready') return undefined;
  const { entry, muted, subsong } = state.player.song;
  return { from: 'screen', entries: [entry], muted, subsong };
}

function openExport(state: AppState): Step {
  const subject = exportSubjectOf(state);
  if (state.export.kind !== 'idle' || subject === undefined) return still(state);
  return still({ ...state, export: { kind: 'choosing', subject, channels: 'all' } });
}

function startExport(state: AppState, format: Format): Step {
  if (state.export.kind !== 'choosing') return still(state);
  const job = state.exports + 1;
  const { subject, channels } = state.export;
  return {
    state: { ...state, exports: job, export: { kind: 'reading', subject, channels, job, format } },
    effects: [{ kind: 'exportRead', job, entries: subject.entries }],
  };
}

function namesOf(playlist: Playlist, id: EntryId): SongNames {
  const entry = playlist.entries.find((candidate) => candidate.id === id);
  if (entry === undefined) throw new Error(`entry ${id} of an export is not in the playlist`);
  return { title: entry.info.kind === 'ready' ? entry.info.title : '', file: entry.name };
}

/** Uses screen subsong for screen exports, 0 for selection exports. */
export function subjectNames(playlist: Playlist, subject: ExportSubject): readonly SongNames[] {
  return subject.entries.map((id) => ({ ...namesOf(playlist, id), subsong: subject.from === 'screen' ? subject.subsong : 0 }));
}

function renderSongs(playlist: Playlist, entries: OneOrMore<EntryId>): OneOrMore<RenderSong> {
  const lengthOf = (id: EntryId): number | undefined => {
    const info = playlist.entries.find((entry) => entry.id === id)?.info;
    return info?.kind === 'ready' && info.seconds > 0 ? info.seconds : undefined;
  };
  const known = entries.map(lengthOf).filter((seconds) => seconds !== undefined);
  const mean = known.length === 0 ? 1 : known.reduce((sum, seconds) => sum + seconds, 0) / known.length;
  const song = (entry: EntryId): RenderSong => ({ entry, weight: lengthOf(entry) ?? mean });
  const [first, ...rest] = entries;
  return [song(first), ...rest.map(song)];
}

function filesRead(state: AppState, job: number, files: readonly (Blob | undefined)[]): Step {
  const reading = state.export;
  if (reading.kind !== 'reading' || reading.job !== job) return still(state);
  const { subject, channels, format } = reading;
  if (files.length !== subject.entries.length) throw new Error(`${files.length} files read for an export of ${subject.entries.length} songs`);
  const read = oneOrMore(
    subject.entries.flatMap((entry, index) => {
      const file = files[index];
      return file === undefined ? [] : [{ entry, file }];
    }),
  );
  const missing = subject.entries.filter((_, index) => files[index] === undefined);
  if (read === undefined) return still({ ...state, export: { kind: 'failed', subject, reason: { kind: 'unreadable' } } });
  const [first, ...rest] = read;
  const songs = renderSongs(state.playlist, [first.entry, ...rest.map(({ entry }) => entry)]);
  const muted = subject.from === 'screen' && channels === 'unmuted' ? subject.muted : [];
  return {
    state: { ...state, export: { kind: 'rendering', subject, channels, job, format, songs, missing, song: 0, done: 0 } },
    effects: [
      {
        kind: 'exportStart',
        job,
        songs: read.map(({ entry, file }) => ({ name: namesOf(state.playlist, entry).file, file, muted, song: subject.from === 'screen' ? subject.subsong : 0 })),
        format,
        interpolation: state.interpolation,
        modFilter: state.modFilter,
        playAs: state.playAs,
      },
    ],
  };
}

type Rendering = Extract<Export, { readonly kind: 'rendering' }>;

function renderOf(exporting: Export, job: number): Rendering | undefined {
  return exporting.kind === 'rendering' && exporting.job === job ? exporting : undefined;
}

/** Weighted completion ratio in 0..1 across all songs in the render. */
export function exportShare(render: Rendering): number {
  const total = render.songs.reduce((sum, song) => sum + song.weight, 0);
  const done = render.songs.reduce((sum, song, index) => sum + (index < render.song ? song.weight : index === render.song ? song.weight * render.done : 0), 0);
  return done / total;
}

function songIndex(render: Rendering, song: number): number {
  if (!Number.isInteger(song) || song < 0 || song >= render.songs.length) throw new Error(`the export worker named song ${song} of ${render.songs.length}`);
  return song;
}

function progressed(state: AppState, job: number, song: number, done: number): Step {
  const render = renderOf(state.export, job);
  if (render === undefined) return still(state);
  const at = songIndex(render, song);
  const share = Math.min(Math.max(done, 0), 1);
  if (at < render.song || (at === render.song && share <= render.done)) return still(state);
  return still({ ...state, export: { ...render, song: at, done: share } });
}

function exportDone(state: AppState, job: number, file: Blob, unread: readonly number[]): Step {
  const render = renderOf(state.export, job);
  if (render === undefined) return still(state);
  const skipped = new Set(unread.map((song) => songIndex(render, song)));
  if (skipped.size !== unread.length || skipped.size === render.songs.length) throw new Error(`the export worker left out songs ${JSON.stringify(unread)} of ${render.songs.length}`);
  const left = new Set([...render.missing, ...render.songs.filter((_, index) => skipped.has(index)).map((song) => song.entry)]);
  const { entries } = render.subject;
  const [only, ...others] = subjectNames(state.playlist, render.subject);
  const name = only !== undefined && others.length === 0 ? fileName(only.title, only.file, render.format, only.subsong) : ARCHIVE_NAME;
  const named = entries.filter((entry) => left.has(entry)).map((entry) => namesOf(state.playlist, entry).file);
  return { state: { ...state, export: NO_EXPORT }, effects: [{ kind: 'exportSave', file, name, songs: entries.length, unread: named }] };
}

function dismissExport(state: AppState): Step {
  const exporting = state.export;
  switch (exporting.kind) {
    case 'idle':
      return still(state);
    case 'choosing':
    case 'failed':
      return closeExport(state);
    case 'reading':
      return still({ ...state, export: { kind: 'choosing', subject: exporting.subject, channels: exporting.channels } });
    case 'rendering':
      return { state: { ...state, export: { kind: 'choosing', subject: exporting.subject, channels: exporting.channels } }, effects: [{ kind: 'exportCancel' }] };
    default:
      return unreachable(exporting);
  }
}

function selecting(state: AppState): Selection {
  return state.selection ?? { ids: [], anchor: state.playlist.current };
}

function inOrder(list: Playlist, ids: readonly EntryId[]): readonly EntryId[] {
  const named = new Set(ids);
  return list.entries.filter((entry) => named.has(entry.id)).map((entry) => entry.id);
}

function selectionToggled(state: AppState, id: EntryId): Step {
  if (!holds(state.playlist, id)) return still(state);
  const { ids } = selecting(state);
  return still({ ...state, selection: { ids: ids.includes(id) ? ids.filter((one) => one !== id) : inOrder(state.playlist, [...ids, id]), anchor: id } });
}

function selectionRanged(state: AppState, id: EntryId): Step {
  if (!holds(state.playlist, id)) return still(state);
  const { ids, anchor } = selecting(state);
  const order = state.playlist.entries.map((entry) => entry.id);
  const to = order.indexOf(id);
  const from = anchor === undefined ? to : order.indexOf(anchor);
  const range = order.slice(Math.min(from, to), Math.max(from, to) + 1);
  return still({ ...state, selection: { ids: inOrder(state.playlist, [...ids, ...range]), anchor: id } });
}

function selectedRemoved(state: AppState): Step {
  const ids = state.selection?.ids ?? [];
  return ids.length === 0 ? still(state) : afterRemoval({ ...state, selection: undefined }, remove(state.playlist, ids));
}

function keptSelection(selection: Selection | undefined, list: Playlist): Selection | undefined {
  if (selection === undefined || list.entries.length === 0) return undefined;
  const ids = inOrder(list, selection.ids);
  const anchor = selection.anchor !== undefined && holds(list, selection.anchor) ? selection.anchor : undefined;
  const same = anchor === selection.anchor && ids.length === selection.ids.length && ids.every((id, index) => id === selection.ids[index]);
  return same ? selection : { ids, anchor };
}

function afterRemoval(state: AppState, playlist: Playlist): Step {
  const count = state.playlist.entries.length - playlist.entries.length;
  return letGo({ ...state, playlist, undo: count > 0 ? { count, before: state.playlist } : state.undo });
}

function replaced(state: AppState, at: number, subsong: number, effects: readonly Effect[]): Step {
  const kept = then({ state, effects }, letGo);
  const current = kept.state.playlist.current;
  return kept.state.player.kind !== 'idle' || current === undefined ? kept : then(kept, (list) => load(list, current, 'cue', at, 'user', 0, subsong));
}

/** Toggles during solo intentionally keep solo active: double-click fires two toggles before solo. */
export interface Solo {
  readonly channel: number;
  /** Ascending channel indices muted prior to solo, restored on unsolo. */
  readonly mutedBefore: readonly number[];
}

function isChannel(channel: number, module: Module): boolean {
  return Number.isInteger(channel) && channel >= 0 && channel < module.channels;
}

function muteChanges(from: readonly number[], to: readonly number[], channels: number): readonly Effect[] {
  const changes: Effect[] = [];
  for (let channel = 0; channel < channels; channel++) {
    const muted = to.includes(channel);
    if (from.includes(channel) !== muted) changes.push(post({ kind: 'mute', channel, muted }));
  }
  return changes;
}

function soloed(state: AppState, channel: number): Step {
  const player = state.player;
  if (player.kind !== 'ready' || !isChannel(channel, player.song.module)) return still(state);
  const song = player.song;
  const { channels } = song.module;
  if (song.solo?.channel === channel) {
    const restored = song.solo.mutedBefore;
    return { state: withSong(state, { ...song, muted: restored, solo: undefined }), effects: muteChanges(song.muted, restored, channels) };
  }
  const others = Array.from({ length: channels }, (_, other) => other).filter((other) => other !== channel);
  const solo: Solo = { channel, mutedBefore: song.solo?.mutedBefore ?? song.muted };
  return { state: withSong(state, { ...song, muted: others, solo }), effects: muteChanges(song.muted, others, channels) };
}

/** Keeps selection pruned and ordered against playlist after every transition. */
export function transition(state: AppState, message: Message): Step {
  const step = decide(state, message);
  const { playlist, selection } = step.state;
  const kept = playlist === state.playlist ? selection : keptSelection(selection, playlist);
  return kept === selection ? step : { state: { ...step.state, selection: kept }, effects: step.effects };
}

function decide(state: AppState, message: Message): Step {
  switch (message.kind) {
    case 'added': {
      const playlist = append(state.playlist, message.entries, message.seed);
      const ids = message.entries.map((entry) => entry.id);
      const step: Step = { state: { ...state, playlist }, effects: ids.length > 0 ? [{ kind: 'inspect', ids, playAs: state.playAs }] : [] };
      const first = ids[0];
      return state.player.kind !== 'idle' || first === undefined ? step : then(step, (added) => load(added, first, 'cue', 0, 'user', 0, 0));
    }
    case 'inspected':
      return message.playAs !== state.playAs ? still(state) : still({ ...state, playlist: withInfo(state.playlist, message.id, message.info) });
    case 'removed':
      return afterRemoval(state, remove(state.playlist, message.ids));
    case 'currentRemoved':
      return state.playlist.current === undefined ? still(state) : afterRemoval(state, remove(state.playlist, [state.playlist.current]));
    case 'moved':
      return still({ ...state, playlist: move(state.playlist, message.id, message.to) });
    case 'undone':
      return state.undo === undefined ? still(state) : replaced({ ...state, playlist: state.undo.before, undo: undefined }, 0, 0, []);
    case 'repeatSet': {
      const playlist = withRepeat(state.playlist, message.repeat);
      const mode = MODE_FOR[message.repeat];
      if (state.player.kind === 'loading' && state.player.sentMode !== undefined) {
        return {
          state: { ...state, playlist, player: { ...state.player, sentMode: mode } },
          effects: [post({ kind: 'mode', mode })],
        };
      }
      const effects = state.player.kind === 'ready' ? [post({ kind: 'mode', mode })] : [];
      return { state: { ...state, playlist }, effects };
    }
    case 'shuffleSet':
      return still({ ...state, playlist: withShuffle(state.playlist, message.on, message.seed) });
    case 'chosen':
      return holds(state.playlist, message.id) ? choose(state, message.id, 'play', message.subsong) : still(state);
    case 'cued':
      return holds(state.playlist, message.id) ? choose(state, message.id, 'cue', message.subsong) : still(state);
    case 'fileRead':
      return fileRead(state, message.load, message.bytes);
    case 'read':
      return read(state, message.load, message.outcome);
    case 'playToggled': {
      const player = state.player;
      if (player.kind === 'loading') return player.then === 'play' ? pause(state) : play(state);
      return isPlaying(player) ? pause(state) : play(state);
    }
    case 'playRequested':
      return play(state);
    case 'pauseRequested':
      return pause(state);
    case 'stopRequested': {
      const player = state.player;
      // Stop overrides an in-flight load-to-play.
      if (player.kind === 'loading') return still({ ...state, player: { ...player, then: 'cue', at: 0 } });
      if (player.kind !== 'ready') return still(state);
      const pausing = player.song.transport === 'playing' ? [post({ kind: 'pause' })] : [];
      return {
        state: withSong(state, { ...player.song, transport: 'cued' }),
        effects: [...pausing, post({ kind: 'seekTime', seconds: 0 })],
      };
    }
    case 'nextRequested': {
      const next = following(state.playlist, 1, 'user');
      return next === undefined ? still(state) : choose(state, next, 'play');
    }
    case 'previousRequested': {
      if (state.player.kind === 'ready' && positionOf(state.player) > RESTART_SECONDS) return seek(state, 0);
      const previous = following(state.playlist, -1, 'user');
      return previous === undefined ? seek(state, 0) : choose(state, previous, 'play');
    }
    case 'seekRequested':
      return seek(state, message.seconds);
    case 'seekedBy':
      return seek(state, positionOf(state.player) + message.seconds);
    case 'orderChosen': {
      const player = state.player;
      if (player.kind !== 'ready') return still(state);
      const { module, timeline, subsong } = player.song;
      const orders = songOrders(module, timeline, subsong);
      const order = orders[orderIndex(orders, message.order)] ?? 0;
      const at = timeline.orderStarts[order];
      if (at !== undefined) return seek(state, at);
      // Unreached orders lack a timestamp; seek by order and move ended -> paused so Play resumes here.
      const transport = player.song.transport === 'ended' ? 'paused' : player.song.transport;
      return { state: withSong(state, { ...player.song, transport }), effects: [post({ kind: 'seek', order, row: 0 })] };
    }
    case 'subsongChosen': {
      const player = state.player;
      if (player.kind !== 'ready') return still(state);
      const { song } = player;
      const { subsong } = message;
      if (!Number.isInteger(subsong) || subsong < 0 || subsong >= song.subsongs || subsong === song.subsong) return still(state);
      return load(state, song.entry, song.transport === 'playing' ? 'play' : 'cue', 0, 'user', 0, subsong);
    }
    case 'channelToggled': {
      const player = state.player;
      const channel = message.channel;
      if (player.kind !== 'ready' || !isChannel(channel, player.song.module)) return still(state);
      const muted = player.song.muted.includes(message.channel);
      const next = muted ? player.song.muted.filter((channel) => channel !== message.channel) : [...player.song.muted, message.channel].toSorted((a, b) => a - b);
      return { state: withSong(state, { ...player.song, muted: next }), effects: [post({ kind: 'mute', channel: message.channel, muted: !muted })] };
    }
    case 'channelSoloed':
      return soloed(state, message.channel);
    case 'volumeSet': {
      const volume = Math.min(Math.max(message.volume, 0), 1);
      return { state: { ...state, volume }, effects: [{ kind: 'volume', volume }] };
    }
    case 'stereoSeparationSet': {
      const percent = separationOnGrid(message.percent);
      return { state: { ...state, stereoSeparation: percent }, effects: [{ kind: 'stereoSeparation', percent }] };
    }
    case 'interpolationSet':
      return { state: { ...state, interpolation: message.mode }, effects: [{ kind: 'interpolation', mode: message.mode }] };
    case 'modFilterSet':
      return { state: { ...state, modFilter: message.model }, effects: [{ kind: 'modFilter', model: message.model }] };
    case 'playAsSet': {
      if (message.mode === state.playAs) return still(state);
      const next: AppState = { ...state, playAs: message.mode };
      const player = state.player;
      if (player.kind === 'ready') {
        return load(
          next,
          player.song.entry,
          player.song.transport === 'playing' ? 'play' : 'cue',
          positionOf(player),
          'user',
          0,
          player.song.subsong,
        );
      }
      if (player.kind === 'loading') {
        return load(next, player.entry, player.then, player.at, player.cause, player.skipped, player.subsong);
      }
      return still(next);
    }
    case 'audio':
      return fromEngine(state, message.message);
    case 'audioFailed': {
      const player = state.player;
      const quiet = player.kind === 'ready' ? withSong(state, { ...player.song, transport: 'cued' }) : state;
      return still({ ...quiet, audio: message.error });
    }
    case 'restored': {
      const restored: AppState = {
        ...state,
        playlist: message.playlist,
        volume: Math.min(Math.max(message.volume, 0), 1),
        stereoSeparation: separationOnGrid(message.stereoSeparation),
        interpolation: message.interpolation,
        modFilter: message.modFilter,
        playAs: message.playAs,
      };
      const effects: Effect[] = [
        { kind: 'volume', volume: restored.volume },
        { kind: 'stereoSeparation', percent: restored.stereoSeparation },
        { kind: 'interpolation', mode: restored.interpolation },
        { kind: 'modFilter', model: restored.modFilter },
      ];
      const pending = message.playlist.entries.filter((entry) => entry.info.kind === 'pending').map((entry) => entry.id);
      if (pending.length > 0) effects.push({ kind: 'inspect', ids: pending, playAs: restored.playAs });
      return replaced(restored, message.at, message.subsong, effects);
    }
    case 'exportOpened':
      return openExport(state);
    case 'exportChannelsSet': {
      const exporting = state.export;
      if (exporting.kind !== 'choosing' || exporting.subject.from !== 'screen') return still(state);
      if (message.channels === 'unmuted' && exporting.subject.muted.length === 0) return still(state);
      return exporting.channels === message.channels ? still(state) : still({ ...state, export: { ...exporting, channels: message.channels } });
    }
    case 'exportChosen':
      return startExport(state, message.format);
    case 'exportFilesRead':
      return filesRead(state, message.job, message.files);
    case 'exportProgress':
      return progressed(state, message.job, message.song, message.done);
    case 'exportDone':
      return exportDone(state, message.job, message.file, message.unread);
    case 'exportFailed': {
      const render = renderOf(state.export, message.job);
      return render === undefined ? still(state) : still({ ...state, export: { kind: 'failed', subject: render.subject, reason: message.reason } });
    }
    case 'exportCanceled':
      return dismissExport(state);
    case 'selectionStarted':
      return state.selection !== undefined || state.playlist.entries.length === 0 ? still(state) : still({ ...state, selection: selecting(state) });
    case 'selectionToggled':
      return selectionToggled(state, message.id);
    case 'selectionRanged':
      return selectionRanged(state, message.id);
    case 'allSelected':
      return state.selection === undefined ? still(state) : still({ ...state, selection: { ...state.selection, ids: state.playlist.entries.map((entry) => entry.id) } });
    case 'noneSelected':
      return state.selection === undefined ? still(state) : still({ ...state, selection: { ...state.selection, ids: [] } });
    case 'selectionEnded':
      return state.selection === undefined ? still(state) : still({ ...state, selection: undefined });
    case 'selectedRemoved':
      return selectedRemoved(state);
    default:
      return unreachable(message);
  }
}
