import { positionOf, type AppState, type Message } from '../../lib/app/state.ts';
import { clock } from '../../lib/view/text.ts';
import { attribute, fillSlider, text, type Dom } from './dom.ts';

export class DockView {
  readonly #dom: Dom;
  #marked: object | undefined;
  #seeking = false;
  #unmutedVolume = 1;

  constructor(dom: Dom, send: (message: Message) => void, volume: () => number) {
    this.#dom = dom;
    dom.playButton.addEventListener('click', () => { send({ kind: 'playToggled' }); });
    dom.stopButton.addEventListener('click', () => { send({ kind: 'stopRequested' }); });
    dom.previousButton.addEventListener('click', () => { send({ kind: 'previousRequested' }); });
    dom.nextButton.addEventListener('click', () => { send({ kind: 'nextRequested' }); });
    dom.seek.addEventListener('pointerdown', () => { this.#seeking = true; });
    dom.seek.addEventListener('input', () => {
      fillSlider(dom.seek);
      attribute(dom.seek, 'aria-valuetext', `${clock(Number(dom.seek.value))} of ${clock(Number(dom.seek.max))}`);
    });
    dom.seek.addEventListener('change', () => {
      this.#seeking = false;
      send({ kind: 'seekRequested', seconds: Number(dom.seek.value) });
    });
    dom.volume.addEventListener('input', () => {
      fillSlider(dom.volume);
      send({ kind: 'volumeSet', volume: Number(dom.volume.value) / 100 });
    });
    dom.muteButton.addEventListener('click', () => {
      const now = volume();
      if (now > 0) this.#unmutedVolume = now;
      send({ kind: 'volumeSet', volume: now > 0 ? 0 : this.#unmutedVolume });
    });
  }

  /** `position`: extrapolated playback position in seconds. */
  render(state: AppState, position: number): void {
    const dom = this.#dom;
    const player = state.player;
    const ready = player.kind === 'ready';
    const playing = ready && player.song.transport === 'playing';
    const loadingToPlay = player.kind === 'loading' && player.then === 'play';
    const hasSongs = state.playlist.entries.length > 0;
    const canPlay = hasSongs && state.audio === undefined;

    dom.playButton.disabled = !canPlay;
    dom.playButton.dataset['playing'] = String(playing || loadingToPlay);
    const playLabel = playing || loadingToPlay ? 'Pause' : 'Play';
    if (dom.playButton.getAttribute('aria-label') !== playLabel) {
      dom.playButton.setAttribute('aria-label', playLabel);
      dom.playButton.title = `${playLabel} (Space)`;
    }
    dom.stopButton.disabled = !ready || player.song.transport === 'cued';
    dom.previousButton.disabled = !hasSongs;
    dom.nextButton.disabled = !hasSongs;

    const length = ready ? player.song.timeline.seconds : 0;
    dom.seek.disabled = !ready;
    dom.seek.max = String(length);
    if (!this.#seeking) {
      dom.seek.value = String(Math.min(position, length));
      text(dom.elapsed, clock(ready ? position : 0));
    } else {
      text(dom.elapsed, clock(Number(dom.seek.value)));
    }
    const shown = this.#seeking ? Number(dom.seek.value) : (ready ? position : 0);
    attribute(dom.seek, 'aria-valuetext', `${clock(shown)} of ${clock(length)}`);
    fillSlider(dom.seek);
    text(dom.length, clock(length));

    const song = ready ? player.song : undefined;
    if (this.#marked !== song) {
      this.#marked = song;
      const starts = song?.timeline.orderStarts ?? [];
      dom.seekOrders.replaceChildren(
        ...starts.flatMap((start, order) => {
          if (start === undefined || order === 0 || length <= 0) return [];
          const mark = document.createElement('i');
          mark.style.left = `${((start / length) * 100).toFixed(3)}%`;
          return [mark];
        }),
      );
    }

    const volume = Math.round(state.volume * 100);
    if (Number(dom.volume.value) !== volume) dom.volume.value = String(volume);
    fillSlider(dom.volume);
    attribute(dom.muteButton, 'aria-pressed', String(volume === 0));
  }
}

/** Extrapolated playback position in seconds, clamped to song length. */
export function positionNow(state: AppState, sinceReportMs: number): number {
  const player = state.player;
  const reported = positionOf(player);
  if (player.kind !== 'ready' || player.song.transport !== 'playing') return reported;
  return Math.min(reported + Math.max(sinceReportMs, 0) / 1000, player.song.timeline.seconds);
}
