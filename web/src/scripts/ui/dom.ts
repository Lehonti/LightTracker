import { MOD_FILTERS, INTERPOLATION_MODES, PLAY_AS_MODES } from '../../lib/engine/protocol.ts';
import { FORMATS } from '../../lib/export/job.ts';

function element<T extends HTMLElement>(id: string, type: new () => T): T {
  const found = document.getElementById(id);
  if (!(found instanceof type)) throw new Error(`the page lacks #${id} as ${type.name}`);
  return found;
}

export function text(element: HTMLElement, words: string): void {
  if (element.textContent !== words) element.textContent = words;
}

export function attribute(element: Element, name: string, value: string | undefined): void {
  if (element.getAttribute(name) === (value ?? null)) return;
  if (value === undefined) element.removeAttribute(name);
  else element.setAttribute(name, value);
}

/** Sets the `--fill` CSS custom property from the slider's current value. */
export function fillSlider(slider: HTMLInputElement): void {
  const min = Number(slider.min);
  const span = Number(slider.max) - min;
  const share = span > 0 ? ((Number(slider.value) - min) / span) * 100 : 0;
  slider.style.setProperty('--fill', `${share.toFixed(2)}%`);
}

function byKey<K extends string, T extends HTMLElement>(keys: readonly K[], prefix: string, type: new () => T): Record<K, T> {
  // Safe cast: `keys` enumerates every member of `K`.
  return Object.fromEntries(keys.map((key) => [key, element(`${prefix}-${key}`, type)])) as Record<K, T>;
}

export function findDom() {
  return {
    app: element('app', HTMLDivElement),
    songTitle: element('song-title', HTMLHeadingElement),
    songDetail: element('song-detail', HTMLParagraphElement),
    addFilesButton: element('add-files-button', HTMLButtonElement),
    addFolderButton: element('add-folder-button', HTMLButtonElement),
    exportButton: element('export-button', HTMLButtonElement),
    subsongs: element('subsongs', HTMLDivElement),
    subsongPrevious: element('subsong-previous', HTMLButtonElement),
    subsongNumber: element('subsong-number', HTMLSpanElement),
    subsongCount: element('subsong-count', HTMLSpanElement),
    subsongNext: element('subsong-next', HTMLButtonElement),
    panelButton: element('panel-button', HTMLButtonElement),
    screen: element('screen', HTMLCanvasElement),
    orders: element('orders', HTMLElement),
    orderRow: element('order-row', HTMLDivElement),
    ordersEarlier: element('orders-earlier', HTMLButtonElement),
    ordersLater: element('orders-later', HTMLButtonElement),
    telemetry: element('telemetry', HTMLDListElement),
    telemetryOrder: element('telemetry-order', HTMLElement),
    telemetryPattern: element('telemetry-pattern', HTMLElement),
    telemetryRow: element('telemetry-row', HTMLElement),
    telemetrySpeed: element('telemetry-speed', HTMLElement),
    telemetryTempo: element('telemetry-tempo', HTMLElement),
    warning: element('warning', HTMLParagraphElement),
    welcome: element('welcome', HTMLElement),
    welcomeText: element('welcome-text', HTMLParagraphElement),
    welcomeFiles: element('welcome-files', HTMLButtonElement),
    welcomeFolder: element('welcome-folder', HTMLButtonElement),
    welcomeDemo: element('welcome-demo', HTMLButtonElement),
    playlistSummary: element('playlist-summary', HTMLParagraphElement),
    playlistItems: element('playlist-items', HTMLOListElement),
    rowTemplate: element('row-template', HTMLTemplateElement),
    shuffleButton: element('shuffle-button', HTMLButtonElement),
    repeatButton: element('repeat-button', HTMLButtonElement),
    panelAddFiles: element('panel-add-files', HTMLButtonElement),
    panelAddFolder: element('panel-add-folder', HTMLButtonElement),
    removeCurrentButton: element('remove-current-button', HTMLButtonElement),
    panelClose: element('panel-close', HTMLButtonElement),
    separation: element('separation', HTMLInputElement),
    separationValue: element('separation-value', HTMLOutputElement),
    separationReset: element('separation-reset', HTMLButtonElement),
    interpolationMode: byKey(INTERPOLATION_MODES, 'interpolation', HTMLInputElement),
    modFilterModel: byKey(MOD_FILTERS, 'mod-filter', HTMLInputElement),
    playAsMode: byKey(PLAY_AS_MODES, 'play-as', HTMLInputElement),
    stopButton: element('stop-button', HTMLButtonElement),
    previousButton: element('previous-button', HTMLButtonElement),
    playButton: element('play-button', HTMLButtonElement),
    nextButton: element('next-button', HTMLButtonElement),
    elapsed: element('elapsed', HTMLSpanElement),
    length: element('length', HTMLSpanElement),
    seekOrders: element('seek-orders', HTMLDivElement),
    seek: element('seek', HTMLInputElement),
    muteButton: element('mute-button', HTMLButtonElement),
    volume: element('volume', HTMLInputElement),
    dockPanelButton: element('dock-panel-button', HTMLButtonElement),
    toast: element('toast', HTMLDivElement),
    toastText: element('toast-text', HTMLSpanElement),
    toastAction: element('toast-action', HTMLButtonElement),
    exportDialog: element('export-dialog', HTMLDialogElement),
    exportTitle: element('export-title', HTMLHeadingElement),
    exportChannels: element('export-channels', HTMLDivElement),
    exportChannelsAll: element('export-channels-all', HTMLButtonElement),
    exportChannelsUnmuted: element('export-channels-unmuted', HTMLButtonElement),
    exportSeparation: element('export-separation', HTMLParagraphElement),
    exportInterpolation: element('export-interpolation', HTMLParagraphElement),
    exportModFilter: element('export-mod-filter', HTMLParagraphElement),
    exportPlayAs: element('export-play-as', HTMLParagraphElement),
    exportChoice: byKey(FORMATS, 'export-choice', HTMLButtonElement),
    exportSize: byKey(FORMATS, 'export-size', HTMLSpanElement),
    exportFormat: element('export-format', HTMLSpanElement),
    exportPercent: element('export-percent', HTMLSpanElement),
    exportBar: element('export-bar', HTMLProgressElement),
    exportName: element('export-name', HTMLParagraphElement),
    exportReason: element('export-reason', HTMLParagraphElement),
    exportDismiss: element('export-dismiss', HTMLButtonElement),
    filesInput: element('files-input', HTMLInputElement),
    folderInput: element('folder-input', HTMLInputElement),
    channels: element('channels', HTMLDivElement),
    channelControls: element('channel-controls', HTMLDivElement),
    channelStatus: element('channel-status', HTMLParagraphElement),
    lanesLeft: element('lanes-left', HTMLButtonElement),
    lanesRight: element('lanes-right', HTMLButtonElement),
    lanesTrack: element('lanes-track', HTMLDivElement),
    lanesSegments: element('lanes-segments', HTMLDivElement),
    zoomOut: element('zoom-out', HTMLButtonElement),
    zoomIn: element('zoom-in', HTMLButtonElement),
    keysButton: element('keys-button', HTMLButtonElement),
    songTextButton: element('song-text-button', HTMLButtonElement),
    songTextSheet: element('song-text-sheet', HTMLDialogElement),
    songTextClose: element('song-text-close', HTMLButtonElement),
    songTextTitle: element('song-text-title', HTMLHeadingElement),
    songTextOrigin: element('song-text-origin', HTMLParagraphElement),
    songTextMessagePart: element('song-text-message-part', HTMLElement),
    songTextMessage: element('song-text-message', HTMLPreElement),
    songTextInstrumentsPart: element('song-text-instruments-part', HTMLElement),
    songTextInstruments: element('song-text-instruments', HTMLOListElement),
    songTextNotesPart: element('song-text-notes-part', HTMLElement),
    songTextNotes: element('song-text-notes', HTMLUListElement),
    songTextNone: element('song-text-none', HTMLParagraphElement),
    keysSheet: element('keys-sheet', HTMLDialogElement),
    keysClose: element('keys-close', HTMLButtonElement),
    playlistPanel: element('playlist', HTMLElement),
    selectButton: element('select-button', HTMLButtonElement),
    selectionBar: element('selection-bar', HTMLDivElement),
    selectionCount: element('selection-count', HTMLParagraphElement),
    selectAllButton: element('select-all-button', HTMLButtonElement),
    selectionExport: element('selection-export', HTMLButtonElement),
    selectionRemove: element('selection-remove', HTMLButtonElement),
    selectionDone: element('selection-done', HTMLButtonElement),
  };
}

export type Dom = ReturnType<typeof findDom>;
