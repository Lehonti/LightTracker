import type { Dom } from './dom.ts';

const SHOWN_MS = 7000;

type Stay = 'briefly' | 'untilDismissed';

export class Toast {
  readonly #dom: Dom;
  #action: (() => void) | undefined;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(dom: Dom) {
    this.#dom = dom;
    dom.toastAction.addEventListener('click', () => {
      const action = this.#action;
      this.#hide();
      action?.();
    });
  }

  show(words: string, action: { readonly label: string; readonly run: () => void } | undefined, stay: Stay): void {
    const dom = this.#dom;
    dom.toastText.textContent = words;
    this.#action = action?.run;
    dom.toastAction.hidden = action === undefined;
    dom.toastAction.textContent = action?.label ?? '';
    dom.toast.hidden = false;
    clearTimeout(this.#timer);
    if (stay === 'briefly') this.#timer = setTimeout(() => { this.#hide(); }, SHOWN_MS);
  }

  #hide(): void {
    clearTimeout(this.#timer);
    this.#action = undefined;
    this.#dom.toast.hidden = true;
  }
}
