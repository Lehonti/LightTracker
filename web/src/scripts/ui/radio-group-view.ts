import type { AppState, Message } from '../../lib/app/state.ts';

export class RadioGroupView<K extends string> {
  readonly #radios: Readonly<Record<K, HTMLInputElement>>;
  readonly #pick: (state: AppState) => K;
  #drawn: K | undefined;

  constructor(
    keys: readonly K[],
    radios: Readonly<Record<K, HTMLInputElement>>,
    pick: (state: AppState) => K,
    message: (key: K) => Message,
    send: (message: Message) => void,
  ) {
    this.#radios = radios;
    this.#pick = pick;
    for (const key of keys) {
      radios[key].addEventListener('change', () => {
        send(message(key));
      });
    }
  }

  render(state: AppState): void {
    const value = this.#pick(state);
    if (value === this.#drawn) return;
    this.#drawn = value;
    this.#radios[value].checked = true;
  }
}
