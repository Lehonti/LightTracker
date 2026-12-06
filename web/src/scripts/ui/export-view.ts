import { exportShare, exportSubjectOf, subjectNames, type AppState, type Export, type Message } from '../../lib/app/state.ts';
import {
  estimatedBytes,
  exportFailureWords,
  exportTitle,
  fileName,
  FORMAT_TABLE,
  FORMATS,
  percentWords,
  sizeWords,
  songProgressWords,
  type Format,
  type SongNames,
} from '../../lib/export/job.ts';
import { modFilterNote, interpolationNote, playAsNote, separationNote } from '../../lib/app/words.ts';
import type { EntryId, Playlist } from '../../lib/playlist/playlist.ts';
import { unreachable } from '../../lib/result.ts';
import { text, type Dom } from './dom.ts';

type Step = 'choosing' | 'rendering' | 'failed';

function stepOf(kind: Exclude<Export['kind'], 'idle'>): Step {
  switch (kind) {
    case 'choosing':
    case 'failed':
      return kind;
    case 'reading':
    case 'rendering':
      return 'rendering';
    default:
      return unreachable(kind);
  }
}

function isRunning(exporting: Export): boolean {
  return exporting.kind === 'reading' || exporting.kind === 'rendering';
}

function lengthsOf(playlist: Playlist, entries: readonly EntryId[]): readonly number[] {
  return entries.flatMap((id) => {
    const info = playlist.entries.find((entry) => entry.id === id)?.info;
    return info?.kind === 'ready' ? [info.seconds] : [];
  });
}

export class ExportView {
  readonly #dom: Dom;
  #step: Step | undefined;
  #lastFormat: Format | undefined;
  #opener: HTMLButtonElement;

  constructor(dom: Dom, send: (message: Message) => void, exporting: () => Export) {
    this.#dom = dom;
    this.#opener = dom.exportButton;
    for (const opener of [dom.exportButton, dom.selectionExport]) {
      opener.addEventListener('click', () => {
        this.#opener = opener;
        send({ kind: 'exportOpened' });
      });
    }
    for (const format of FORMATS) dom.exportChoice[format].addEventListener('click', () => { send({ kind: 'exportChosen', format }); });
    dom.exportChannelsAll.addEventListener('click', () => { send({ kind: 'exportChannelsSet', channels: 'all' }); });
    dom.exportChannelsUnmuted.addEventListener('click', () => { send({ kind: 'exportChannelsSet', channels: 'unmuted' }); });
    dom.exportDismiss.addEventListener('click', () => { send({ kind: 'exportCanceled' }); });
    dom.exportDialog.addEventListener('cancel', (event) => {
      // During active export, Escape cancels back to choices instead of closing the modal.
      if (!isRunning(exporting())) return;
      event.preventDefault();
      send({ kind: 'exportCanceled' });
    });
    dom.exportDialog.addEventListener('close', () => {
      // Browser-initiated close: cancel twice if running so state returns to idle.
      if (isRunning(exporting())) send({ kind: 'exportCanceled' });
      if (exporting().kind !== 'idle') send({ kind: 'exportCanceled' });
      this.#step = undefined;
    });
    // Restore focus in the `open` mutation microtask rather than the async `close` event so later input isn't clobbered;
    // fall back to exportButton if the opener (e.g. selection bar) hid or the dialog opened via keyboard.
    new MutationObserver(() => {
      if (dom.exportDialog.open) return;
      (this.#opener.checkVisibility({ visibilityProperty: true }) ? this.#opener : dom.exportButton).focus();
      this.#opener = dom.exportButton;
    }).observe(dom.exportDialog, { attributes: true, attributeFilter: ['open'] });
  }

  render(state: AppState): void {
    const dom = this.#dom;
    const exporting = state.export;
    const subject = exportSubjectOf(state);
    dom.exportButton.disabled = subject === undefined;
    const label = subject?.from === 'selection' ? 'Export the selected songs' : 'Export this song';
    if (dom.exportButton.getAttribute('aria-label') !== label) {
      dom.exportButton.setAttribute('aria-label', label);
      dom.exportButton.title = `${label} (E)`;
    }
    if (exporting.kind === 'idle') {
      if (dom.exportDialog.open) dom.exportDialog.close();
      return;
    }
    const { entries } = exporting.subject;
    const songs = subjectNames(state.playlist, exporting.subject);
    text(dom.exportTitle, exportTitle(songs));
    dom.exportChannels.hidden = exporting.subject.from !== 'screen';
    const step = stepOf(exporting.kind);
    if (dom.exportDialog.dataset['step'] !== step) dom.exportDialog.dataset['step'] = step;
    switch (exporting.kind) {
      case 'choosing': {
        if (exporting.subject.from === 'screen') {
          const mutedCount = exporting.subject.muted.length;
          dom.exportChannelsAll.setAttribute('aria-pressed', String(exporting.channels === 'all'));
          dom.exportChannelsUnmuted.setAttribute('aria-pressed', String(exporting.channels === 'unmuted'));
          dom.exportChannelsUnmuted.disabled = mutedCount === 0;
          text(dom.exportChannelsUnmuted, mutedCount > 0 ? `Without ${mutedCount} muted` : 'Without muted');
        }
        const lengths = lengthsOf(state.playlist, entries);
        for (const format of FORMATS) {
          const bytes = lengths.reduce((sum, seconds) => sum + estimatedBytes(format, seconds), 0);
          text(dom.exportSize[format], lengths.length === 0 ? '' : sizeWords(bytes));
        }
        const showNote = (el: HTMLElement, words: string | undefined): void => {
          el.hidden = words === undefined;
          text(el, words ?? '');
        };
        showNote(dom.exportSeparation, separationNote(state.stereoSeparation));
        showNote(dom.exportInterpolation, interpolationNote(state.interpolation));
        showNote(dom.exportModFilter, modFilterNote(state.modFilter));
        showNote(dom.exportPlayAs, playAsNote(state.playAs));
        text(dom.exportDismiss, 'Cancel');
        break;
      }
      case 'reading':
        this.#progress(exporting.format, 0, this.#line(songs, 0, exporting.format));
        break;
      case 'rendering': {
        const current = exporting.songs[exporting.song];
        if (current === undefined) throw new Error(`a render on song ${exporting.song} of ${exporting.songs.length}`);
        this.#progress(exporting.format, exportShare(exporting), this.#line(songs, entries.indexOf(current.entry), exporting.format));
        break;
      }
      case 'failed':
        text(dom.exportReason, exportFailureWords(exporting.reason, entries.length));
        text(dom.exportDismiss, 'Close');
        break;
      default:
        unreachable(exporting);
    }
    if (!dom.exportDialog.open) dom.exportDialog.showModal();
    if (this.#step !== step) {
      this.#step = step;
      this.#focusStep(step);
    }
  }

  #line(songs: readonly SongNames[], at: number, format: Format): string {
    const [only, ...others] = songs;
    const song = songs[at];
    if (only === undefined || song === undefined) throw new Error(`song ${at} of an export of ${songs.length}`);
    return others.length === 0 ? fileName(only.title, only.file, format, only.subsong) : songProgressWords(at + 1, songs.length, song);
  }

  #progress(format: Format, share: number, line: string): void {
    const dom = this.#dom;
    this.#lastFormat = format;
    text(dom.exportFormat, FORMAT_TABLE[format].name);
    text(dom.exportPercent, percentWords(share));
    text(dom.exportName, line);
    dom.exportBar.value = share;
    text(dom.exportDismiss, 'Cancel');
  }

  #focusStep(step: Step): void {
    const dom = this.#dom;
    switch (step) {
      case 'choosing':
        dom.exportChoice[this.#lastFormat ?? FORMATS[0]].focus();
        return;
      case 'rendering':
      case 'failed':
        dom.exportDismiss.focus();
        return;
      default:
        unreachable(step);
    }
  }
}
