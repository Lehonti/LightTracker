import type { AppState, Message } from '../../lib/app/state.ts';
import type { EntryId } from '../../lib/playlist/playlist.ts';
import { text, type Dom } from './dom.ts';

export class SubsongView {
  readonly #dom: Dom;
  // Retain subsong count while switching subsongs so the control doesn't flicker away.
  #known: { readonly entry: EntryId; readonly subsongs: number } | undefined;
  #ready: number | undefined;

  constructor(dom: Dom, send: (message: Message) => void) {
    this.#dom = dom;
    const step = (by: -1 | 1): void => {
      if (this.#ready !== undefined) send({ kind: 'subsongChosen', subsong: this.#ready + by });
    };
    dom.subsongPrevious.addEventListener('click', () => { step(-1); });
    dom.subsongNext.addEventListener('click', () => { step(1); });
  }

  render(state: AppState): void {
    const dom = this.#dom;
    const player = state.player;
    if (player.kind === 'ready') this.#known = { entry: player.song.entry, subsongs: player.song.subsongs };
    const known = this.#known;
    const shown =
      player.kind === 'ready'
        ? { subsong: player.song.subsong, subsongs: player.song.subsongs }
        : player.kind === 'loading' && known?.entry === player.entry
          ? { subsong: player.subsong, subsongs: known.subsongs }
          : undefined;
    this.#ready = player.kind === 'ready' ? player.song.subsong : undefined;
    const many = shown !== undefined && shown.subsongs > 1;
    if (dom.subsongs.hidden === many) dom.subsongs.hidden = !many;
    if (shown === undefined || !many) return;
    text(dom.subsongNumber, String(shown.subsong + 1));
    text(dom.subsongCount, String(shown.subsongs));
    // Use aria-disabled rather than disabled so endpoint buttons retain focus.
    const ready = this.#ready !== undefined;
    dom.subsongPrevious.setAttribute('aria-disabled', String(!ready || shown.subsong === 0));
    dom.subsongNext.setAttribute('aria-disabled', String(!ready || shown.subsong === shown.subsongs - 1));
  }
}
