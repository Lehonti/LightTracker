import type { AppState, Message } from '../../lib/app/state.ts';
import { STEREO_SEPARATION } from '../../lib/engine/protocol.ts';
import { fillSlider, text, type Dom } from './dom.ts';

export class SeparationView {
  readonly #dom: Dom;
  #drawn: number | undefined;

  constructor(dom: Dom, send: (message: Message) => void) {
    this.#dom = dom;
    dom.separation.addEventListener('input', () => {
      fillSlider(dom.separation);
      send({ kind: 'stereoSeparationSet', percent: Number(dom.separation.value) });
    });
    dom.separationReset.addEventListener('click', () => {
      send({ kind: 'stereoSeparationSet', percent: STEREO_SEPARATION.neutral });
    });
  }

  render(state: AppState): void {
    const percent = state.stereoSeparation;
    if (percent === this.#drawn) return;
    this.#drawn = percent;
    const dom = this.#dom;
    dom.separation.value = String(percent);
    const words = `${percent}%`;
    dom.separation.setAttribute('aria-valuetext', words);
    text(dom.separationValue, words);
    fillSlider(dom.separation);
    // Use aria-disabled rather than disabled so Reset retains focus when activated.
    dom.separationReset.setAttribute('aria-disabled', String(percent === STEREO_SEPARATION.neutral));
  }
}
