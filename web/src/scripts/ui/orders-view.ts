import { actionOf, ORDERS_KEYS } from '../../lib/app/keys.ts';
import type { AppState, Message } from '../../lib/app/state.ts';
import { orderIndex, patternAt, songOrders } from '../../lib/module.ts';
import { unreachable } from '../../lib/result.ts';
import { atEnd, pageScroll, revealScroll, type RowView, type Span, wholeInView } from '../../lib/view/strip-pages.ts';
import { hex2 } from '../../lib/view/text.ts';
import { attribute, type Dom } from './dom.ts';
import { pressOf } from './press.ts';
import { wheelPixels } from './wheel.ts';

// Pause auto-follow for this long after manual scroll.
const REST_MS = 4000;

export class OrdersView {
  readonly #dom: Dom;
  readonly #send: (message: Message) => void;
  #buttons: HTMLButtonElement[] = [];
  #orders: readonly number[] = [];
  #load: number | undefined;
  #currentOrder: number | undefined;
  #tabOrder = 0;
  // Last programmatic scrollLeft; deviations >1 px count as user scroll.
  #placed = 0;
  #restUntil = 0;
  #restTimer: ReturnType<typeof setTimeout> | undefined;
  #hovered = false;
  #behind = false;

  constructor(dom: Dom, send: (message: Message) => void) {
    this.#dom = dom;
    this.#send = send;
    // Prevent mouse click from moving focus into the strip, which would pause auto-follow.
    dom.orders.addEventListener('mousedown', (event) => {
      if (event.button === 0 && event.target instanceof Element && event.target.closest('button.order') !== null) event.preventDefault();
    });
    dom.orders.addEventListener('click', (event) => {
      const target = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('button.order') : null;
      if (target === null) return;
      const order = Number(target.dataset['order']);
      if (Number.isInteger(order) && order >= 0) this.#send({ kind: 'orderChosen', order });
    });
    dom.orders.addEventListener('keydown', (event) => {
      const action = actionOf([ORDERS_KEYS], pressOf(event));
      if (action === undefined || this.#buttons.length === 0) return;
      event.preventDefault();
      event.stopPropagation();
      const focused = document.activeElement instanceof HTMLButtonElement ? this.#buttons.indexOf(document.activeElement) : -1;
      const from = focused >= 0 ? focused : this.#tabOrder;
      let next: number;
      switch (action.kind) {
        case 'focus':
          next = from + action.step;
          break;
        case 'page': {
          const whole = wholeInView(this.#spans(), this.#view());
          next = from + action.step * (whole === undefined ? 1 : whole.last - whole.first + 1);
          break;
        }
        case 'end':
          next = action.which === 'first' ? 0 : this.#buttons.length - 1;
          break;
        default:
          return unreachable(action);
      }
      next = Math.max(0, Math.min(this.#buttons.length - 1, next));
      this.#setTabStop(next);
      this.#buttons[next]?.focus({ preventScroll: true });
      this.#reveal(next);
    });
    dom.orders.addEventListener('focusin', (event) => {
      const focused = event.target instanceof HTMLButtonElement ? this.#buttons.indexOf(event.target) : -1;
      if (focused >= 0) this.#setTabStop(focused);
    });
    dom.orders.addEventListener('focusout', (event) => {
      if (event.relatedTarget instanceof Node && dom.orders.contains(event.relatedTarget)) return;
      if (this.#currentOrder !== undefined) this.#setTabStop(this.#currentOrder);
      this.#follow(false);
    });
    dom.orders.addEventListener('scroll', () => {
      if (Math.abs(dom.orders.scrollLeft - this.#placed) > 1) this.#rest();
      this.#arrows();
    }, { passive: true });
    for (const [button, step] of [[dom.ordersEarlier, -1], [dom.ordersLater, 1]] as const) {
      button.addEventListener('click', () => { if (button.getAttribute('aria-disabled') !== 'true') this.#page(step); });
    }
    dom.orderRow.addEventListener('wheel', (event) => { this.#wheel(event); }, { passive: false });
    dom.orderRow.addEventListener('pointerenter', (event) => { if (event.pointerType === 'mouse') this.#hovered = true; });
    dom.orderRow.addEventListener('pointerleave', (event) => {
      if (event.pointerType !== 'mouse') return;
      this.#hovered = false;
      this.#follow();
    });
    new ResizeObserver(() => { this.#arrows(); }).observe(dom.orders);
  }

  render(state: AppState): void {
    const ready = state.player.kind === 'ready';
    const readyAttr = String(ready);
    if (this.#dom.orders.dataset['ready'] !== readyAttr) {
      this.#dom.orders.dataset['ready'] = readyAttr;
      this.#dom.orderRow.dataset['ready'] = readyAttr;
    }
    if (state.player.kind !== 'ready') return;
    const { song } = state.player;
    if (this.#load !== song.load) {
      this.#load = song.load;
      this.#currentOrder = undefined;
      this.#tabOrder = 0;
      this.#orders = songOrders(song.module, song.timeline, song.subsong);
      const buttons = this.#orders.map((order, index) => {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'order';
        button.dataset['order'] = String(order);
        const ord = hex2(order);
        const pat = hex2(patternAt(song.module, order) ?? 0);
        button.textContent = ord;
        button.setAttribute('aria-label', `Order ${ord}, pattern ${pat}`);
        button.title = `Order ${ord} · pattern ${pat}`;
        button.tabIndex = index === 0 ? 0 : -1;
        return button;
      });
      this.#buttons = buttons;
      this.#dom.orders.replaceChildren(...buttons);
      this.#restUntil = 0;
      this.#behind = false;
      this.#placeAt(0);
    }
    if (this.#buttons.length === 0) return;
    const order = orderIndex(this.#orders, song.view.order);
    const roving = this.#roving();
    if (this.#currentOrder !== order) {
      if (this.#currentOrder !== undefined) this.#buttons[this.#currentOrder]?.removeAttribute('aria-current');
      this.#buttons[order]?.setAttribute('aria-current', 'true');
      this.#currentOrder = order;
      this.#behind = true;
      if (!roving) this.#setTabStop(order);
    } else if (!roving && this.#tabOrder !== order) {
      this.#setTabStop(order);
    }
    this.#follow(roving);
  }

  #roving(): boolean {
    return this.#dom.orders.contains(document.activeElement);
  }

  #follow(roving = this.#roving()): void {
    const order = this.#currentOrder;
    if (order === undefined || !this.#behind || roving || this.#hovered || performance.now() < this.#restUntil) return;
    this.#behind = false;
    this.#center(order);
  }

  #setTabStop(index: number): void {
    if (index === this.#tabOrder) return;
    const previous = this.#buttons[this.#tabOrder];
    if (previous !== undefined) previous.tabIndex = -1;
    const next = this.#buttons[index];
    if (next !== undefined) next.tabIndex = 0;
    this.#tabOrder = index;
  }

  #view(): RowView {
    const strip = this.#dom.orders;
    const style = getComputedStyle(strip);
    return {
      scroll: strip.scrollLeft,
      width: strip.clientWidth,
      padStart: Number.parseFloat(style.paddingLeft) || 0,
      padEnd: Number.parseFloat(style.paddingRight) || 0,
      maxScroll: Math.max(0, strip.scrollWidth - strip.clientWidth),
    };
  }

  #spans(): Span[] {
    return this.#buttons.map((button) => ({ left: button.offsetLeft, right: button.offsetLeft + button.offsetWidth }));
  }

  #rest(): void {
    this.#restUntil = performance.now() + REST_MS;
    // Catch up after rest expires even when paused (no animation frames).
    clearTimeout(this.#restTimer);
    this.#restTimer = setTimeout(() => { this.#follow(); }, REST_MS + 50);
  }

  #page(step: -1 | 1): void {
    const view = this.#view();
    const left = pageScroll(this.#spans(), view, step);
    this.#rest();
    if (left === view.scroll) return;
    this.#dom.orders.scrollTo({ left, behavior: 'instant' });
    this.#arrows();
  }

  // Map vertical wheel to horizontal scroll; let native horizontal scroll over the strip and Ctrl/Meta zoom pass through.
  #wheel(event: WheelEvent): void {
    const strip = this.#dom.orders;
    if (event.ctrlKey || event.metaKey || strip.scrollWidth <= strip.clientWidth) return;
    const sideways = Math.abs(event.deltaX) > Math.abs(event.deltaY);
    if (sideways && event.target instanceof Node && strip.contains(event.target)) return;
    const delta = sideways ? event.deltaX : event.deltaY;
    if (delta === 0) return;
    event.preventDefault();
    this.#rest();
    strip.scrollBy({ left: wheelPixels(delta, event.deltaMode), behavior: 'instant' });
    this.#arrows();
  }

  // Native focus scrolling can leave the button partially clipped.
  #reveal(index: number): void {
    const button = this.#buttons[index];
    if (button === undefined) return;
    const view = this.#view();
    const left = revealScroll({ left: button.offsetLeft, right: button.offsetLeft + button.offsetWidth }, view);
    if (left === view.scroll) return;
    this.#dom.orders.scrollTo({ left, behavior: 'instant' });
    this.#arrows();
  }

  #center(index: number): void {
    const active = this.#buttons[index];
    if (active === undefined) return;
    this.#placeAt(Math.max(0, active.offsetLeft - (this.#dom.orders.clientWidth - active.offsetWidth) / 2));
  }

  #placeAt(left: number): void {
    const strip = this.#dom.orders;
    strip.scrollTo({ left, behavior: 'instant' });
    this.#placed = strip.scrollLeft;
    this.#arrows();
  }

  // Sync arrow states immediately after programmatic scroll (the scroll event fires a frame later).
  #arrows(): void {
    const strip = this.#dom.orders;
    const view = { scroll: strip.scrollLeft, width: strip.clientWidth, padStart: 0, padEnd: 0, maxScroll: Math.max(0, strip.scrollWidth - strip.clientWidth) };
    const none = this.#buttons.length === 0;
    // Use aria-disabled instead of disabled so focused arrows don't drop focus.
    attribute(this.#dom.ordersEarlier, 'aria-disabled', String(none || atEnd(view, -1)));
    attribute(this.#dom.ordersLater, 'aria-disabled', String(none || atEnd(view, 1)));
  }
}
