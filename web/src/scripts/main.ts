import type { AudioError } from '../lib/app/failure.ts';
import { actionOf, PAGE_KEYS, type PageAction } from '../lib/app/keys.ts';
import { INITIAL, subjectNames, transition, type AppState, type Effect, type Message } from '../lib/app/state.ts';
import { failureWords } from '../lib/app/words.ts';
import { MOD_FILTERS, INTERPOLATION_MODES, PLAY_AS_MODES, nextModFilter, nextInterpolation, nextPlayAs, type PlayAs } from '../lib/engine/protocol.ts';
import { exportedWords, stoppedWords } from '../lib/export/job.ts';
import { MAX_IMPORT_FILES, planImport } from '../lib/import/plan.ts';
import { MODULE_MAX_BYTES, orderStep, songOrders, songTitle } from '../lib/module.ts';
import { restoredPlaylist, type StoredSession } from '../lib/persist/session.ts';
import { entryId, holds, type Entry, type EntryId } from '../lib/playlist/playlist.ts';
import { PRODUCT } from '../lib/product.ts';
import { err, unreachable, type Result } from '../lib/result.ts';
import { parseColor, type Color } from '../lib/view/color.ts';
import { fontPxFor, zoomStep, type LaneLayout, type Zoom } from '../lib/view/lanes.ts';
import { smoothRow, songSpanOf, type SongSpan } from '../lib/view/timeline.ts';
import { AudioOut } from './audio-out.ts';
import { Painter, type FontMetrics, type Palette } from './draw.ts';
import { fetchDemo } from './demo.ts';
import { Exporter } from './exporter.ts';
import { fromDrop, fromFiles, type Found, type Walk } from './import.ts';
import { Inspector } from './inspector.ts';
import { Library, type StoreError } from './library.ts';
import { sessionStore } from './session-store.ts';
import { onLaunch } from './launch.ts';
import { logOnce } from './log.ts';
import { registerOffline } from './offline.ts';
import { MediaSessionBridge, type NowPlaying } from './media-session.ts';
import { ChannelStrip, type Lanes } from './ui/channel-strip.ts';
import { DockView, positionNow } from './ui/dock-view.ts';
import { RadioGroupView } from './ui/radio-group-view.ts';
import { SeparationView } from './ui/separation-view.ts';
import { SongTextView } from './ui/song-text-view.ts';
import { SubsongView } from './ui/subsong-view.ts';
import { findDom } from './ui/dom.ts';
import { ExportView } from './ui/export-view.ts';
import { OrdersView } from './ui/orders-view.ts';
import { PlaylistView } from './ui/playlist-view.ts';
import { pressOf } from './ui/press.ts';
import { listenForGestures } from './ui/screen-gestures.ts';
import { renderScreen } from './ui/screen-view.ts';
import { Toast } from './ui/toast.ts';
import { LaneWheel } from './ui/wheel.ts';
import { zoomStore } from './zoom-store.ts';

const dom = findDom();
dom.folderInput.webkitdirectory = true;
const maybeContext = dom.screen.getContext('2d');
if (maybeContext === null) throw new Error('the browser cannot draw on a canvas');
const canvas = maybeContext;
const painter = new Painter(canvas);

let state = INITIAL;
let reportedAt = performance.now();
const files = new Map<EntryId, Blob>();
let lastEntryId = 0;
// Scope storage per BASE_URL: github.io project sites share one origin.
const STORE_NAME = `${PRODUCT.name} ${import.meta.env.BASE_URL}`;
const library = Library.open(STORE_NAME).then(fromStore);
const sessions = sessionStore(() => localStorage, `${STORE_NAME} session`);

function report(error: unknown): void {
  logOnce('unexpected failure', error);
  toast.show('Something went wrong. Reloading the page may help.', undefined, 'briefly');
}
addEventListener('error', (event) => { report(event.error); });
addEventListener('unhandledrejection', (event) => { report(event.reason); });

let fullNotified = false;

function storeFailed(error: StoreError): void {
  switch (error.kind) {
    case 'full':
      if (!fullNotified) {
        fullNotified = true;
        toast.show('Your browser has no room left to keep these files; they play until the page is closed.', undefined, 'briefly');
      }
      break;
    case 'unavailable':
    case 'unreadable':
      logOnce('store unavailable', error);
      break;
    default:
      unreachable(error);
  }
}

function fromStore<T>(answer: Result<T, StoreError>): T | undefined {
  if (answer.ok) return answer.value;
  storeFailed(answer.error);
  return undefined;
}

async function inStore<T>(work: (store: Library) => Promise<Result<T, StoreError>>): Promise<T | undefined> {
  const store = await library;
  return store === undefined ? undefined : fromStore(await work(store));
}

// Load id of a trapped worklet engine; Play/seek reloads it on a fresh node.
let trappedLoad: number | undefined;

const toast = new Toast(dom);
const audio = new AudioOut(
  (message) => {
    reportedAt = performance.now();
    dispatch({ kind: 'audio', message });
  },
  (error: AudioError) => {
    logOnce('audio output failed', error);
    dispatch({ kind: 'audioFailed', error });
    if (state.player.kind === 'ready') {
      toast.show(failureWords({ kind: 'silent', error }), undefined, 'untilDismissed');
    }
  },
  report,
  (id: number) => {
    if (loadOf(state.player) === id) {
      trappedLoad = id;
      dispatch({ kind: 'pauseRequested' });
      toast.show('Playback stopped on an engine error. Choose another song or play again.', undefined, 'briefly');
    }
  },
);
const inspector = new Inspector(report);
const media = new MediaSessionBridge(dispatch);
const playlistView = new PlaylistView(dom, dispatch);
const ordersView = new OrdersView(dom, dispatch);
const dock = new DockView(dom, dispatch, () => state.volume);
const separationView = new SeparationView(dom, dispatch);
const interpolationView = new RadioGroupView(
  INTERPOLATION_MODES,
  dom.interpolationMode,
  (s) => s.interpolation,
  (mode) => ({ kind: 'interpolationSet', mode }),
  dispatch,
);
const modFilterView = new RadioGroupView(
  MOD_FILTERS,
  dom.modFilterModel,
  (s) => s.modFilter,
  (model) => ({ kind: 'modFilterSet', model }),
  dispatch,
);
const playAsView = new RadioGroupView(
  PLAY_AS_MODES,
  dom.playAsMode,
  (s) => s.playAs,
  (mode) => ({ kind: 'playAsSet', mode }),
  dispatch,
);
const subsongView = new SubsongView(dom, dispatch);
const songTextView = new SongTextView(dom, () => state);
const exportView = new ExportView(dom, dispatch, () => state.export);

const exporter = new Exporter(dispatch, (job, cause) => {
  logOnce('export stopped', cause);
  dispatch({ kind: 'exportFailed', job, reason: { kind: 'stopped' } });
});

// Delay revokeObjectURL: browsers that prompt before download read the blob after click() returns.
const SAVED_URL_MS = 60_000;

function save(file: Blob, name: string): void {
  const url = URL.createObjectURL(file);
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.hidden = true;
  let clicked = false;
  try {
    document.body.append(link);
    link.click();
    clicked = true;
  } finally {
    link.remove();
    if (!clicked) URL.revokeObjectURL(url);
  }
  setTimeout(() => { URL.revokeObjectURL(url); }, SAVED_URL_MS);
}

function perform(effect: Effect): void {
  switch (effect.kind) {
    case 'post':
      audio.post(effect.message);
      break;
    case 'wake':
      audio.wake();
      media.arm();
      break;
    case 'read':
      readSong(effect.entry, effect.load, effect.subsong, effect.playAs).catch(report);
      break;
    case 'inspect':
      enqueueInspect(effect.ids, effect.playAs);
      break;
    case 'volume':
      audio.setVolume(effect.volume);
      break;
    case 'stereoSeparation':
      audio.setStereoSeparation(effect.percent);
      break;
    case 'interpolation':
      audio.setInterpolation(effect.mode);
      break;
    case 'modFilter':
      audio.setModFilter(effect.model);
      break;
    case 'exportRead':
      readExport(effect.job, effect.entries).catch(report);
      break;
    case 'exportStart':
      exporter.start(effect.job, effect.songs, effect.format, effect.interpolation, effect.modFilter, effect.playAs);
      break;
    case 'exportCancel':
      exporter.cancel();
      break;
    case 'exportSave':
      save(effect.file, effect.name);
      if (effect.unread.length > 0) toast.show(exportedWords(effect.songs, effect.unread), undefined, 'briefly');
      break;
    default:
      unreachable(effect);
  }
}

const USER_SEEKS: ReadonlySet<Message['kind']> = new Set([
  'orderChosen',
  'seekRequested',
  'seekedBy',
  'previousRequested',
  'stopRequested',
]);

function dispatch(message: Message): void {
  if (
    trappedLoad !== undefined &&
    state.player.kind === 'ready' &&
    state.player.song.load === trappedLoad
  ) {
    const { entry: id, subsong } = state.player.song;
    if (message.kind === 'playToggled' || message.kind === 'playRequested') {
      trappedLoad = undefined;
      dispatch({ kind: 'chosen', id, subsong });
      return;
    }
    if (USER_SEEKS.has(message.kind)) {
      trappedLoad = undefined;
      dispatch({ kind: 'cued', id, subsong });
      return;
    }
  }
  const before = state;
  const step = transition(state, message);
  state = step.state;
  if (trappedLoad !== undefined && loadOf(state.player) !== trappedLoad) trappedLoad = undefined;
  for (const effect of step.effects) perform(effect);
  // Wake the silent worklet on cued user seeks so the updated view arrives immediately.
  if (
    state.audio === undefined &&
    USER_SEEKS.has(message.kind) &&
    step.effects.some((effect) => effect.kind === 'post' && (effect.message.kind === 'seek' || effect.message.kind === 'seekTime'))
  ) {
    audio.wake();
  }
  if (state.audio !== undefined && before.player.kind !== 'ready' && state.player.kind === 'ready') {
    toast.show(failureWords({ kind: 'silent', error: state.audio }), undefined, 'untilDismissed');
  }
  if (state.undo !== before.undo && state.undo !== undefined) {
    const { count } = state.undo;
    toast.show(`Removed ${count} ${count === 1 ? 'song' : 'songs'}`, {
      label: 'Undo',
      run: () => { dispatch({ kind: 'undone' }); },
    }, 'briefly');
  }
  const running = before.export.kind === 'reading' || before.export.kind === 'rendering' ? before.export : undefined;
  if (running !== undefined && state.export.kind === 'idle' && message.kind !== 'exportDone') {
    toast.show(stoppedWords(subjectNames(before.playlist, running.subject)), undefined, 'briefly');
  }
  if (
    state.playlist !== before.playlist ||
    state.volume !== before.volume ||
    state.stereoSeparation !== before.stereoSeparation ||
    state.interpolation !== before.interpolation ||
    state.modFilter !== before.modFilter ||
    state.playAs !== before.playAs ||
    subsongOf(state.player) !== subsongOf(before.player)
  ) {
    keepSoon();
  }
  stale = true;
  // Push media state immediately; hidden/locked tabs receive no rAF ticks.
  media.render(nowPlaying());
}

function isReferenced(id: EntryId): boolean {
  return holds(state.playlist, id) || (state.undo !== undefined && holds(state.undo.before, id));
}

async function fileOf(id: EntryId): Promise<Blob | undefined> {
  const cached = files.get(id);
  if (cached !== undefined) return cached;
  const file = await inStore((store) => store.readFile(id));
  if (file !== undefined && isReferenced(id)) files.set(id, file);
  return file;
}

async function readSong(id: EntryId, load: number, subsong: number, playAs: PlayAs): Promise<void> {
  const file = await fileOf(id);
  if (file === undefined) {
    dispatch({ kind: 'read', load, outcome: err({ kind: 'notKept' }) });
    return;
  }
  if (file.size > MODULE_MAX_BYTES) {
    dispatch({ kind: 'read', load, outcome: err({ kind: 'format', error: { kind: 'tooLarge', bytes: file.size } }) });
    return;
  }
  await Promise.all([
    file.arrayBuffer().then(
      (buffer) => {
        dispatch({ kind: 'fileRead', load, bytes: new Uint8Array(buffer) });
      },
      (error: unknown) => {
        if (error instanceof DOMException) dispatch({ kind: 'read', load, outcome: err({ kind: 'unreadable' }) });
        else throw error;
      },
    ),
    inspector.song(file, subsong, playAs).then((outcome) => {
      dispatch({ kind: 'read', load, outcome });
    }),
  ]);
}

const EXPORT_READ_CONCURRENCY = 4;

async function readExport(job: number, entries: readonly EntryId[]): Promise<void> {
  const results: (Blob | undefined)[] = Array.from({ length: entries.length }, () => undefined);
  let next = 0;
  const worker = async (): Promise<void> => {
    while (next < entries.length) {
      if (state.export.kind !== 'reading' || state.export.job !== job) return;
      const index = next++;
      const entry = entries[index];
      if (entry !== undefined) results[index] = await fileOf(entry);
    }
  };
  await Promise.all(Array.from({ length: Math.min(EXPORT_READ_CONCURRENCY, entries.length) }, worker));
  if (state.export.kind !== 'reading' || state.export.job !== job) return;
  dispatch({ kind: 'exportFilesRead', job, files: results });
}

const inspectQueue: { readonly id: EntryId; readonly playAs: PlayAs }[] = [];
let inspecting = false;

function enqueueInspect(ids: readonly EntryId[], playAs: PlayAs): void {
  for (let i = inspectQueue.length - 1; i >= 0; i--) {
    const item = inspectQueue[i];
    if (item === undefined || item.playAs !== playAs || !holds(state.playlist, item.id)) inspectQueue.splice(i, 1);
  }
  for (const id of ids) inspectQueue.push({ id, playAs });
  if (!inspecting) drainInspect().catch(report);
}

async function drainInspect(): Promise<void> {
  inspecting = true;
  try {
    for (;;) {
      const item = inspectQueue.shift();
      if (item === undefined) return;
      if (item.playAs !== state.playAs || !holds(state.playlist, item.id)) continue;
      await summarize(item.id, item.playAs);
    }
  } finally {
    inspecting = false;
  }
}

async function summarize(id: EntryId, playAs: PlayAs): Promise<void> {
  const file = await fileOf(id);
  if (playAs !== state.playAs || !holds(state.playlist, id)) return;
  const outcome = file === undefined ? err({ kind: 'notKept' } as const) : await inspector.summary(file, playAs);
  dispatch({ kind: 'inspected', id, playAs, info: outcome.ok ? { kind: 'ready', ...outcome.value } : { kind: 'failed', failure: outcome.error } });
}

function seed(): number {
  return crypto.getRandomValues(new Uint32Array(1))[0] ?? 0;
}

function add(walk: Walk): readonly EntryId[] {
  const remaining = Math.max(0, MAX_IMPORT_FILES - state.playlist.entries.length);
  const plan = planImport<Found>(walk.found, remaining);
  const added = plan.accepted.map((found) => ({ id: entryId(++lastEntryId), found }));
  const ids = added.map(({ id }) => id);
  const entries: Entry[] = added.map(({ id, found }) => {
    files.set(id, found.file);
    return { id, name: found.name, path: found.path, bytes: found.bytes, info: { kind: 'pending' } };
  });
  if (entries.length > 0) {
    dispatch({ kind: 'added', entries, seed: seed() });
    inStore((store) => store.saveFiles(added.map(({ id, found }) => ({ id, file: found.file }))))
      .then((saved) => { if (saved !== undefined) fullNotified = false; })
      .catch(report);
  }
  const left = plan.notModules + plan.tooLarge + plan.overLimit + walk.unreadable;
  const summary = `Added ${entries.length} ${entries.length === 1 ? 'song' : 'songs'}`;
  const skipped = left === 0 ? '' : `; left out ${left} ${left === 1 ? 'file' : 'files'} that ${left === 1 ? 'is not a module' : 'are not modules'} the player opens`;
  if (left > 0 || entries.length > 1) toast.show(`${summary}${skipped}.`, undefined, 'briefly');
  return ids;
}


let demoArriving = false;
let demoEntryId: EntryId | undefined;
function loadDemo(play: boolean): void {
  if (!play && demoEntryId !== undefined && holds(state.playlist, demoEntryId)) {
    dispatch({ kind: 'cued', id: demoEntryId });
    return;
  }
  if (demoArriving) return;
  demoArriving = true;
  // Wake audio synchronously inside the click gesture before awaiting fetchDemo.
  if (play) audio.wake();
  fetchDemo()
    .then((fetched) => {
      if (!fetched.ok) {
        logOnce('demo song unavailable', fetched.error);
        toast.show('The demo song could not be loaded. Check the connection, then try again.', undefined, 'briefly');
        return;
      }
      const [id] = add(fromFiles([fetched.value]));
      if (id === undefined) return;
      demoEntryId = id;
      if (play) dispatch({ kind: 'chosen', id });
      else if (state.playlist.current !== id) dispatch({ kind: 'cued', id });
    })
    .catch(report)
    .finally(() => { demoArriving = false; });
}
dom.welcomeDemo.addEventListener('click', () => { loadDemo(true); });


let keepTimer: ReturnType<typeof setTimeout> | undefined;
const kept = new Set<EntryId>();

function subsongOf(player: AppState['player']): number {
  return player.kind === 'ready' ? player.song.subsong : player.kind === 'loading' ? player.subsong : 0;
}

function loadOf(player: AppState['player']): number | undefined {
  return player.kind === 'ready' ? player.song.load : player.kind === 'loading' ? player.load : undefined;
}

function session(): StoredSession {
  return {
    ...state.playlist,
    position: state.player.kind === 'loading' ? state.player.at : positionNow(state, performance.now() - reportedAt),
    volume: state.volume,
    stereoSeparation: state.stereoSeparation,
    interpolation: state.interpolation,
    modFilter: state.modFilter,
    playAs: state.playAs,
    subsong: subsongOf(state.player),
  };
}

function keepNow(): void {
  clearTimeout(keepTimer);
  const saved = sessions.save(session());
  if (!saved.ok) {
    storeFailed(saved.error);
    return;
  }
  fullNotified = false;
  const named = new Set<EntryId>([...state.playlist.entries, ...(state.undo?.before.entries ?? [])].map((entry) => entry.id));
  const gone = [...kept].filter((id) => !named.has(id));
  if (gone.length === 0) return;
  for (const id of gone) {
    kept.delete(id);
    files.delete(id);
  }
  inStore((store) => store.forgetFiles(gone)).catch(report);
}

function keepSoon(): void {
  for (const entry of state.playlist.entries) kept.add(entry.id);
  clearTimeout(keepTimer);
  keepTimer = setTimeout(keepNow, 400);
}

addEventListener('pagehide', keepNow);
setInterval(() => { if (state.player.kind === 'ready' && state.player.song.transport === 'playing') keepNow(); }, 5000);

let firstLane = 0;
let layout: LaneLayout | undefined;
const zooms = zoomStore(() => localStorage, `${STORE_NAME} lane detail`);
let zoom = keptZoom();

function keptZoom(): Zoom {
  const kept = zooms.load();
  if (kept.ok) return kept.value ?? 'auto';
  logOnce('lane detail not read', kept.error);
  return 'auto';
}

function zoomedTo(direction: 'in' | 'out'): Zoom | undefined {
  return layout === undefined ? undefined : zoomStep(direction, layout.detail, (wanted) => painter.layoutAt(wanted));
}

const lanes: Lanes = {
  layout: () => layout,
  first: () => firstLane,
  scrollTo(first) {
    if (layout !== undefined) firstLane = Math.min(Math.max(first, 0), layout.maxFirstLane);
  },
  canZoom: (direction) => zoomedTo(direction) !== undefined,
  zoom(direction) {
    const next = zoomedTo(direction);
    if (next === undefined) return;
    zoom = next;
    const kept = zooms.save(next);
    if (!kept.ok) logOnce('lane detail not kept', kept.error);
  },
};
const laneWheel = new LaneWheel(lanes);
const strip = new ChannelStrip(dom, lanes, laneWheel, (into) => { painter.channelLight(into); }, dispatch);
listenForGestures(dom.screen, lanes, dispatch, laneWheel);


let stale = false;

function nowPlaying(): NowPlaying | undefined {
  const player = state.player;
  if (player.kind !== 'ready') return undefined;
  const entry = state.playlist.entries.find((candidate) => candidate.id === player.song.entry);
  const title = songTitle(player.song.module.title, entry?.name ?? PRODUCT.name);
  return {
    title: player.song.subsong > 0 ? `${title} (song ${player.song.subsong + 1})` : title,
    artist: entry?.name ?? '',
    album: PRODUCT.name,
    playing: player.song.transport === 'playing',
    duration: player.song.timeline.seconds,
    position: positionNow(state, performance.now() - reportedAt),
  };
}

function render(): void {
  stale = false;
  playlistView.render(state);
  separationView.render(state);
  interpolationView.render(state);
  modFilterView.render(state);
  playAsView.render(state);
  subsongView.render(state);
  songTextView.render(state);
  renderScreen(dom, state);
  ordersView.render(state);
  exportView.render(state);
  strip.render(state);
}

const screenFamily = getComputedStyle(document.documentElement).getPropertyValue('--face-screen').trim();
if (screenFamily === '') throw new Error('the stylesheet lacks the --face-screen token');
let measured: FontMetrics | undefined;
function metrics(fontPx: number): FontMetrics {
  if (measured?.fontPx !== fontPx) {
    canvas.font = `${fontPx}px ${screenFamily}`;
    measured = { family: screenFamily, fontPx, charWidth: canvas.measureText('0').width };
  }
  return measured;
}

const lightScheme = matchMedia('(prefers-color-scheme: light)');
let palette: Palette | undefined;
function readPalette(): Palette {
  const style = getComputedStyle(document.documentElement);
  const color = (name: string): Color => {
    const parsed = parseColor(style.getPropertyValue(name));
    if (!parsed.ok) throw new Error(`the stylesheet's ${name} is not a color the canvas reads: ${parsed.error.kind}`);
    return parsed.value;
  };
  return {
    ground: color('--space-1'),
    glass: color('--space-2'),
    glassEdge: color('--line'),
    ink: color('--ink'),
    inkDim: color('--ink-2'),
    inkMuted: color('--ink-3'),
    inkFaint: color('--line-strong'),
    now: color('--now'),
    nowSoft: color('--now-soft'),
    light: lightScheme.matches,
  };
}
lightScheme.addEventListener('change', () => { palette = undefined; });

let walked: { readonly load: number; readonly span: SongSpan } | undefined;

function paint(): void {
  requestAnimationFrame(paint);
  if (stale) render();
  const position = positionNow(state, performance.now() - reportedAt);
  dock.render(state, position);
  const player = state.player;
  if (player.kind !== 'ready') return;
  const scale = window.devicePixelRatio || 1;
  const box = dom.screen.getBoundingClientRect();
  const width = Math.max(1, Math.round(box.width * scale));
  const height = Math.max(1, Math.round(box.height * scale));
  if (dom.screen.width !== width || dom.screen.height !== height) {
    dom.screen.width = width;
    dom.screen.height = height;
  }
  canvas.setTransform(scale, 0, 0, scale, 0, 0);
  palette ??= readPalette();
  const now = performance.now();
  const sounding = player.song.transport === 'playing';
  if (walked?.load !== player.song.load) {
    walked = { load: player.song.load, span: songSpanOf(player.song.module, player.song.timeline, player.song.subsong) };
  }
  layout = painter.paint(
    box.width,
    box.height,
    {
      module: player.song.module,
      words: player.song.words,
      view: player.song.view,
      muted: player.song.muted,
      solo: player.song.solo?.channel,
      firstLane,
      zoom,
      loops: state.playlist.repeat === 'one',
      song: walked.span,
      row: smoothRow(player.song.view, now - reportedAt, sounding),
      now,
      sounding,
    },
    palette,
    metrics(fontPxFor(box.width)),
  );
  firstLane = layout.firstLane;
  strip.frame(layout);
}


const wide = matchMedia('(min-width: 1024px)');
let panelOpener: HTMLElement | undefined;
function setPanel(open: boolean, interactive = false): void {
  if (!open && state.selection !== undefined) dispatch({ kind: 'selectionEnded' });
  const overlay = !wide.matches;
  if (interactive && overlay && open && document.activeElement instanceof HTMLElement) {
    panelOpener = document.activeElement;
  }
  dom.app.dataset['panel'] = open ? 'open' : 'closed';
  dom.panelButton.setAttribute('aria-pressed', String(open));
  dom.dockPanelButton.setAttribute('aria-pressed', String(open));
  if (interactive && overlay) {
    if (open) {
      const target = dom.panelClose.offsetParent !== null ? dom.panelClose : dom.shuffleButton;
      target.focus();
    } else if (panelOpener?.isConnected && panelOpener.offsetParent !== null) {
      panelOpener.focus();
      panelOpener = undefined;
    }
  }
}
setPanel(wide.matches);
wide.addEventListener('change', () => { setPanel(wide.matches); });
const togglePanel = (): void => { setPanel(dom.app.dataset['panel'] !== 'open', true); };
dom.panelButton.addEventListener('click', togglePanel);
dom.dockPanelButton.addEventListener('click', togglePanel);
dom.panelClose.addEventListener('click', () => { setPanel(false, true); });

for (const button of [dom.addFilesButton, dom.welcomeFiles, dom.panelAddFiles]) button.addEventListener('click', () => { dom.filesInput.click(); });
for (const button of [dom.addFolderButton, dom.welcomeFolder, dom.panelAddFolder]) button.addEventListener('click', () => { dom.folderInput.click(); });
for (const input of [dom.filesInput, dom.folderInput]) {
  input.addEventListener('change', () => {
    add(fromFiles(input.files ?? []));
    input.value = '';
  });
}
dom.shuffleButton.addEventListener('click', () => { dispatch({ kind: 'shuffleSet', on: state.playlist.shuffle === undefined, seed: seed() }); });
dom.repeatButton.addEventListener('click', () => {
  const next = { off: 'all', all: 'one', one: 'off' } as const;
  dispatch({ kind: 'repeatSet', repeat: next[state.playlist.repeat] });
});

addEventListener('dragover', (event) => {
  if (!event.dataTransfer?.types.includes('Files')) return;
  event.preventDefault();
  document.body.dataset['dragging'] = 'true';
});
addEventListener('dragleave', (event) => { if (event.relatedTarget === null) document.body.dataset['dragging'] = 'false'; });
addEventListener('drop', (event) => {
  document.body.dataset['dragging'] = 'false';
  const data = event.dataTransfer;
  if (data === null || !data.types.includes('Files')) return;
  event.preventDefault();
  fromDrop(data).then(add).catch(report);
});


function openKeys(): void {
  if (!dom.keysSheet.open) dom.keysSheet.showModal();
}
dom.keysButton.addEventListener('click', openKeys);
dom.keysClose.addEventListener('click', () => { dom.keysSheet.close(); });

function act(action: PageAction): void {
  const player = state.player;
  switch (action.kind) {
    case 'playToggled':
      dispatch({ kind: 'playToggled' });
      return;
    case 'stopped':
      dispatch({ kind: 'stopRequested' });
      return;
    case 'song':
      dispatch({ kind: action.step > 0 ? 'nextRequested' : 'previousRequested' });
      return;
    case 'order':
      if (player.kind === 'ready') {
        const { module, timeline, subsong, view } = player.song;
        const next = orderStep(songOrders(module, timeline, subsong), view.order, action.step);
        if (next !== undefined) dispatch({ kind: 'orderChosen', order: next });
      }
      return;
    case 'subsong':
      if (player.kind === 'ready') dispatch({ kind: 'subsongChosen', subsong: player.song.subsong + action.step });
      return;
    case 'seek':
      dispatch({ kind: 'seekedBy', seconds: action.seconds });
      return;
    case 'sound':
      dom.muteButton.click();
      return;
    case 'interpolation':
      dispatch({ kind: 'interpolationSet', mode: nextInterpolation(state.interpolation) });
      return;
    case 'modFilter':
      dispatch({ kind: 'modFilterSet', model: nextModFilter(state.modFilter) });
      return;
    case 'playAs':
      dispatch({ kind: 'playAsSet', mode: nextPlayAs(state.playAs) });
      return;
    case 'laneMuted':
    case 'laneSoloed': {
      const channel = player.kind === 'ready' ? layout?.lanes[action.lane]?.channel : undefined;
      if (channel !== undefined) dispatch(action.kind === 'laneMuted' ? { kind: 'channelToggled', channel } : { kind: 'channelSoloed', channel });
      return;
    }
    case 'lanes':
      lanes.scrollTo(Math.round(firstLane) + action.step);
      return;
    case 'zoom':
      lanes.zoom(action.direction);
      return;
    case 'playlist':
      togglePanel();
      return;
    case 'add':
      (action.what === 'folder' ? dom.folderInput : dom.filesInput).click();
      return;
    case 'export':
      dispatch({ kind: 'exportOpened' });
      return;
    case 'doneSelecting':
      dispatch({ kind: 'selectionEnded' });
      return;
    case 'undo':
      if (state.undo !== undefined) dispatch({ kind: 'undone' });
      return;
    case 'songText':
      songTextView.open(state);
      return;
    case 'keys':
      openKeys();
      return;
    default:
      unreachable(action);
  }
}

addEventListener('keydown', (event) => {
  if (state.export.kind !== 'idle' || dom.keysSheet.open || dom.songTextSheet.open) return;
  const target = event.target;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) return;
  const action = actionOf(PAGE_KEYS, pressOf(event));
  // Let Space activate focused buttons natively.
  if (action === undefined || (action.kind === 'playToggled' && target instanceof HTMLButtonElement)) return;
  if (action.kind === 'doneSelecting' && state.selection === undefined) {
    if (!wide.matches && dom.app.dataset['panel'] === 'open') {
      event.preventDefault();
      setPanel(false, true);
    }
    return;
  }
  event.preventDefault();
  act(action);
});


render();
requestAnimationFrame(paint);
document.fonts.load(`24px ${screenFamily}`).then(
  () => { measured = undefined; },
  (error: unknown) => { if (!(error instanceof DOMException)) report(error); },
);

const last = fromStore(sessions.load());
if (last !== undefined) {
  for (const entry of last.entries) {
    kept.add(entry.id);
    lastEntryId = Math.max(lastEntryId, entry.id);
  }
  dispatch({
    kind: 'restored',
    playlist: restoredPlaylist(last),
    at: last.position,
    volume: last.volume,
    stereoSeparation: last.stereoSeparation,
    interpolation: last.interpolation,
    modFilter: last.modFilter,
    playAs: last.playAs,
    subsong: last.subsong,
  });
}
registerOffline(
  (apply) => { toast.show(`A new version of ${PRODUCT.name} is ready.`, { label: 'Restart', run: apply }, 'untilDismissed'); },
  () => { toast.show(`${PRODUCT.name} was updated in another tab.`, { label: 'Reload', run: () => { location.reload(); } }, 'untilDismissed'); },
);
onLaunch({
  files: (launched) => { add(fromFiles(launched)); },
  demo: () => { loadDemo(false); },
});
// ?demo app shortcut cues without waking audio before a user gesture.
const startUrl = new URL(location.href);
if (startUrl.searchParams.has('demo')) {
  startUrl.searchParams.delete('demo');
  history.replaceState(null, '', `${startUrl.pathname}${startUrl.search}${startUrl.hash}`);
  loadDemo(false);
}
