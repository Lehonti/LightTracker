import type { AppState, Song } from '../../lib/app/state.ts';
import { songText } from '../../lib/app/song-text.ts';
import { text, type Dom } from './dom.ts';

export class SongTextView {
  readonly #dom: Dom;
  #shown: number | undefined;

  constructor(dom: Dom, state: () => AppState) {
    this.#dom = dom;
    dom.songTextButton.addEventListener('click', () => { this.open(state()); });
    dom.songTextClose.addEventListener('click', () => { dom.songTextSheet.close(); });
  }

  open(state: AppState): void {
    const player = state.player;
    if (player.kind !== 'ready' || this.#dom.songTextSheet.open) return;
    this.#fill(state, player.song);
    this.#dom.songTextSheet.showModal();
  }

  render(state: AppState): void {
    const dom = this.#dom;
    const player = state.player;
    const ready = player.kind === 'ready';
    if (dom.songTextButton.disabled === ready) dom.songTextButton.disabled = !ready;
    if (!dom.songTextSheet.open) return;
    if (player.kind === 'ready') {
      if (player.song.load !== this.#shown) this.#fill(state, player.song);
    } else if (player.kind !== 'loading') dom.songTextSheet.close();
  }

  #fill(state: AppState, song: Song): void {
    const dom = this.#dom;
    this.#shown = song.load;
    const entry = state.playlist.entries.find((candidate) => candidate.id === song.entry);
    const shown = songText(song.module, song.words, song.warnings, entry?.name ?? '');
    text(dom.songTextTitle, shown.title);
    text(dom.songTextOrigin, shown.origin);
    dom.songTextMessagePart.hidden = shown.message.length === 0;
    dom.songTextMessage.textContent = shown.message.join('\n');
    dom.songTextInstrumentsPart.hidden = shown.instruments.length === 0;
    dom.songTextInstruments.replaceChildren(
      ...shown.instruments.flatMap((instrument) => [
        line(instrument.number, instrument.name),
        ...instrument.samples.map((name) => line('', name, 'sample')),
      ]),
    );
    dom.songTextNotesPart.hidden = shown.notes.length === 0;
    dom.songTextNotes.replaceChildren(
      ...shown.notes.map((note) => {
        const item = document.createElement('li');
        item.textContent = note;
        return item;
      }),
    );
    dom.songTextNone.hidden = shown.message.length > 0 || shown.instruments.length > 0;
  }
}

function line(number: string, name: string, kind?: 'sample'): HTMLLIElement {
  const item = document.createElement('li');
  const numberCell = document.createElement('span');
  numberCell.className = 'number';
  numberCell.textContent = number;
  const nameCell = document.createElement('span');
  if (kind !== undefined) nameCell.className = kind;
  // Keep blank rows non-empty so tracker greeting art preserves vertical spacing.
  nameCell.textContent = name === '' ? ' ' : name;
  item.append(numberCell, nameCell);
  return item;
}
