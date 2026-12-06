import { actionOf, PLAYLIST_KEYS } from '../../lib/app/keys.ts';
import type { AppState, Message } from '../../lib/app/state.ts';
import { failureWords } from '../../lib/app/words.ts';
import { songTitle } from '../../lib/module.ts';
import { entryId, type Entry, type EntryId } from '../../lib/playlist/playlist.ts';
import { unreachable } from '../../lib/result.ts';
import { clock } from '../../lib/view/text.ts';
import { attribute, text, type Dom } from './dom.ts';
import { pressOf } from './press.ts';

// Touch long-press delay (short of OS context menu) and move threshold.
const HOLD_MS = 450;
const HOLD_SLOP_PX = 10;

function rowText(entry: Entry): { title: string; detail: string; length: string } {
  const info = entry.info;
  switch (info.kind) {
    case 'pending':
      return { title: entry.name, detail: entry.path === entry.name ? '' : entry.path, length: '··:··' };
    case 'ready':
      return { title: songTitle(info.title, entry.name), detail: entry.path, length: clock(info.seconds) };
    case 'failed':
      return { title: entry.name, detail: failureWords(info.failure), length: '--:--' };
    default:
      return unreachable(info);
  }
}

function idOf(element: Element | null): EntryId | undefined {
  const row = element?.closest<HTMLLIElement>('li.row');
  const raw = row?.dataset['id'];
  return raw === undefined ? undefined : entryId(Number(raw));
}

export class PlaylistView {
  readonly #dom: Dom;
  readonly #send: (message: Message) => void;
  readonly #rows = new Map<EntryId, HTMLLIElement>();
  #order: readonly EntryId[] = [];
  #drag: { readonly id: EntryId; readonly pointer: number; target: number } | undefined;
  #hold: { readonly pointer: number; readonly x: number; readonly y: number; readonly timer: ReturnType<typeof setTimeout> } | undefined;
  // Suppresses the synthetic click fired after a touch long-press selection.
  #held = false;

  constructor(dom: Dom, send: (message: Message) => void) {
    this.#dom = dom;
    this.#send = send;
    const list = dom.playlistItems;
    list.addEventListener('click', (event) => { this.#click(event); });
    list.addEventListener('keydown', (event) => { this.#key(event); });
    list.addEventListener('pointerdown', (event) => {
      this.#holdStart(event);
      this.#dragStart(event);
    });
    list.addEventListener('pointermove', (event) => {
      this.#holdMove(event);
      this.#dragMove(event);
    });
    list.addEventListener('pointerup', () => {
      this.#holdEnd();
      this.#dragEnd(true);
    });
    list.addEventListener('pointercancel', () => {
      this.#holdEnd();
      this.#dragEnd(false);
    });
    // Suppress touch context menu during/after long-press selection.
    list.addEventListener('contextmenu', (event) => { if (this.#held || this.#hold !== undefined) event.preventDefault(); });
    dom.selectButton.addEventListener('click', () => { send({ kind: 'selectionStarted' }); });
    dom.removeCurrentButton.addEventListener('click', () => { send({ kind: 'currentRemoved' }); });
    dom.selectAllButton.addEventListener('click', () => { send({ kind: dom.selectAllButton.dataset['all'] === 'true' ? 'noneSelected' : 'allSelected' }); });
    dom.selectionRemove.addEventListener('click', () => { send({ kind: 'selectedRemoved' }); });
    dom.selectionDone.addEventListener('click', () => { send({ kind: 'selectionEnded' }); });
  }

  #rowFor(id: EntryId): HTMLLIElement {
    const existing = this.#rows.get(id);
    if (existing !== undefined) return existing;
    const row = this.#dom.rowTemplate.content.firstElementChild?.cloneNode(true);
    if (!(row instanceof HTMLLIElement)) throw new Error('the row template has no row');
    row.dataset['id'] = String(id);
    this.#rows.set(id, row);
    return row;
  }

  render(state: AppState): void {
    const { entries, current } = state.playlist;
    const list = this.#dom.playlistItems;
    const present = new Set(entries.map((entry) => entry.id));
    for (const [id, row] of this.#rows) {
      if (!present.has(id)) {
        row.remove();
        this.#rows.delete(id);
      }
    }
    const { selection } = state;
    const selected = new Set(selection?.ids ?? []);
    entries.forEach((entry, index) => {
      const row = this.#rowFor(entry.id);
      const { title, detail, length } = rowText(entry);
      const state = entry.id === current ? 'current' : entry.info.kind === 'failed' ? 'failed' : '';
      if (row.dataset['state'] !== state) row.dataset['state'] = state;
      set(row, '.index', String(index + 1).padStart(2, '0'));
      set(row, '.title', title);
      set(row, '.file', detail);
      set(row, '.length', length);
      const summary = entry.info.kind === 'failed' ? detail : entry.info.kind === 'pending' ? 'reading' : length;
      label(row, '.row-main', `${title}, ${summary}${entry.id === current ? ', current' : ''}`);
      label(row, '.row-remove', `Remove ${title}`);
      const isSelected = selected.has(entry.id);
      attribute(row, 'data-selected', isSelected ? 'true' : undefined);
      const main = row.querySelector('.row-main');
      if (main !== null) {
        attribute(main, 'aria-current', entry.id === current ? 'true' : undefined);
        attribute(main, 'role', selection === undefined ? undefined : 'checkbox');
        attribute(main, 'aria-checked', selection === undefined ? undefined : String(isSelected));
      }
      if (list.children[index] !== row) list.insertBefore(row, list.children[index] ?? null);
    });
    this.#order = entries.map((entry) => entry.id);

    const seconds = entries.reduce((sum, { info }) => sum + (info.kind === 'ready' ? info.seconds : 0), 0);
    const pending = entries.filter((entry) => entry.info.kind === 'pending').length;
    this.#dom.playlistSummary.textContent =
      entries.length === 0
        ? 'No songs yet'
        : `${entries.length} ${entries.length === 1 ? 'song' : 'songs'} · ${clock(seconds)}${pending > 0 ? ` · reading ${pending}` : ''}`;
    this.#dom.removeCurrentButton.disabled = current === undefined;
    const shuffled = state.playlist.shuffle !== undefined;
    this.#dom.shuffleButton.setAttribute('aria-pressed', String(shuffled));
    const repeat = state.playlist.repeat;
    this.#dom.repeatButton.dataset['repeat'] = repeat;
    this.#dom.repeatButton.setAttribute('aria-pressed', String(repeat !== 'off'));
    this.#dom.repeatButton.setAttribute('aria-label', `Repeat: ${repeat === 'off' ? 'off' : repeat === 'all' ? 'the playlist' : 'this song'}`);
    this.#renderSelection(selection?.ids.length, entries.length);
  }

  #renderSelection(count: number | undefined, entries: number): void {
    const dom = this.#dom;
    dom.selectButton.disabled = entries === 0;
    const selecting = count !== undefined;
    if ((dom.playlistPanel.dataset['selecting'] === 'true') !== selecting) {
      attribute(dom.playlistPanel, 'data-selecting', selecting ? 'true' : undefined);
      // Preserve focus when toggling between header and selection bar.
      const active = document.activeElement;
      if (selecting && active === dom.selectButton) dom.selectAllButton.focus();
      if (!selecting && active instanceof Node && dom.selectionBar.contains(active)) dom.selectButton.focus();
    }
    const chosen = count ?? 0;
    text(dom.selectionCount, `${chosen} selected`);
    const all = selecting && chosen === entries;
    attribute(dom.selectAllButton, 'data-all', String(all));
    text(dom.selectAllButton, all ? 'Select none' : 'Select all');
    dom.selectionExport.disabled = chosen === 0;
    dom.selectionRemove.disabled = chosen === 0;
  }

  #click(event: MouseEvent): void {
    const target = event.target instanceof Element ? event.target : null;
    const id = idOf(target);
    if (id === undefined || target === null) return;
    if (this.#held) {
      this.#held = false;
      return;
    }
    if (target.closest('.row-remove') !== null) {
      this.#send({ kind: 'removed', ids: [id] });
      return;
    }
    if (target.closest('.row-main') === null) return;
    const selecting = this.#dom.playlistPanel.dataset['selecting'] === 'true';
    if (event.shiftKey) this.#send({ kind: 'selectionRanged', id });
    else if (selecting || event.ctrlKey || event.metaKey) this.#send({ kind: 'selectionToggled', id });
    else this.#send({ kind: 'chosen', id });
  }

  #key(event: KeyboardEvent): void {
    // Clear stale long-press flag if touch ended without a click before keyboard use.
    this.#held = false;
    const id = idOf(event.target instanceof Element ? event.target : null);
    const action = actionOf([PLAYLIST_KEYS], pressOf(event));
    if (id === undefined || action === undefined) return;
    event.preventDefault();
    const index = this.#order.indexOf(id);
    switch (action.kind) {
      case 'remove': {
        const neighbor = this.#order[index + 1] ?? this.#order[index - 1];
        this.#send({ kind: 'removed', ids: [id] });
        if (neighbor !== undefined) this.#focus(neighbor);
        return;
      }
      case 'move':
        this.#send({ kind: 'moved', id, to: index + action.step });
        this.#focus(id);
        return;
      case 'focus': {
        const next = this.#order[index + action.step];
        if (next !== undefined) this.#focus(next);
        return;
      }
      default:
        unreachable(action);
    }
  }

  #focus(id: EntryId): void {
    this.#rows.get(id)?.querySelector<HTMLButtonElement>('.row-main')?.focus();
  }

  #holdStart(event: PointerEvent): void {
    this.#held = false;
    this.#holdEnd();
    if (event.pointerType !== 'touch' && event.pointerType !== 'pen') return;
    const target = event.target instanceof Element ? event.target : null;
    const id = idOf(target);
    if (id === undefined || target === null || target.closest('.row-main') === null) return;
    const timer = setTimeout(() => {
      this.#hold = undefined;
      this.#held = true;
      this.#send({ kind: 'selectionToggled', id });
    }, HOLD_MS);
    this.#hold = { pointer: event.pointerId, x: event.clientX, y: event.clientY, timer };
  }

  #holdMove(event: PointerEvent): void {
    const hold = this.#hold;
    if (hold?.pointer !== event.pointerId) return;
    if (Math.hypot(event.clientX - hold.x, event.clientY - hold.y) > HOLD_SLOP_PX) this.#holdEnd();
  }

  #holdEnd(): void {
    if (this.#hold !== undefined) clearTimeout(this.#hold.timer);
    this.#hold = undefined;
  }

  #dragStart(event: PointerEvent): void {
    const target = event.target instanceof Element ? event.target : null;
    if (target === null || target.closest('.grip') === null) return;
    const id = idOf(target);
    if (id === undefined) return;
    event.preventDefault();
    this.#dom.playlistItems.setPointerCapture(event.pointerId);
    this.#drag = { id, pointer: event.pointerId, target: this.#order.indexOf(id) };
  }

  #dragMove(event: PointerEvent): void {
    const drag = this.#drag;
    if (drag?.pointer !== event.pointerId) return;
    for (const row of this.#rows.values()) delete row.dataset['drop'];
    const under = document.elementFromPoint(event.clientX, event.clientY);
    const overId = idOf(under);
    if (overId === undefined) return;
    const row = this.#rows.get(overId);
    if (row === undefined) return;
    const box = row.getBoundingClientRect();
    const after = event.clientY > box.top + box.height / 2;
    row.dataset['drop'] = after ? 'after' : 'before';
    const from = this.#order.indexOf(drag.id);
    const over = this.#order.indexOf(overId);
    const slot = over + (after ? 1 : 0);
    drag.target = slot > from ? slot - 1 : slot;
  }

  #dragEnd(commit: boolean): void {
    const drag = this.#drag;
    this.#drag = undefined;
    for (const row of this.#rows.values()) delete row.dataset['drop'];
    if (drag === undefined || !commit) return;
    if (drag.target !== this.#order.indexOf(drag.id)) this.#send({ kind: 'moved', id: drag.id, to: drag.target });
  }
}

function set(row: HTMLElement, selector: string, text: string): void {
  const element = row.querySelector(selector);
  if (element !== null && element.textContent !== text) element.textContent = text;
}

function label(row: HTMLElement, selector: string, text: string): void {
  row.querySelector(selector)?.setAttribute('aria-label', text);
}
