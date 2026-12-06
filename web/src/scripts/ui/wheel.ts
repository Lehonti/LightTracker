import type { Lanes } from './channel-strip.ts';

const STEP_PIXELS = 100;
// Single wheel notches arrive as >=50 px (100 in Chromium, 53 on some platforms).
const NOTCH_PIXELS = 50;
const STILL_MS = 300;
// WheelEvent.deltaMode units: pixels, lines (3 per notch in Firefox), pages.
const PIXELS_PER_UNIT = [1, STEP_PIXELS / 3, STEP_PIXELS * 3] as const;

/** Converts a WheelEvent delta to pixels using `deltaMode`. */
export function wheelPixels(delta: number, mode: number): number {
  return delta * (PIXELS_PER_UNIT[mode] ?? 1);
}

class WheelSteps {
  #rest = 0;
  #at = Number.NEGATIVE_INFINITY;

  take(delta: number, mode: number, now: number): number {
    const pixels = wheelPixels(delta, mode);
    if (now - this.#at > STILL_MS) this.#rest = 0;
    this.#at = now;
    const total = this.#rest + pixels;
    // `| 0` normalizes -0 to 0.
    const steps = Math.trunc(total / STEP_PIXELS) | 0;
    if (steps === 0 && Math.abs(pixels) >= NOTCH_PIXELS) {
      this.#rest = 0;
      return Math.sign(pixels);
    }
    this.#rest = total - steps * STEP_PIXELS;
    return steps;
  }
}

/** Handles lane scroll and Ctrl/Meta (trackpad pinch) zoom wheel events. */
export class LaneWheel {
  readonly #lanes: Lanes;
  readonly #scroll = new WheelSteps();
  readonly #zoom = new WheelSteps();

  constructor(lanes: Lanes) {
    this.#lanes = lanes;
  }

  /** `upDownScrolls`: true over the strip (vertical wheel scrolls lanes), false over the screen. */
  over(event: WheelEvent, upDownScrolls: boolean): void {
    if (event.ctrlKey || event.metaKey) {
      event.preventDefault();
      const steps = this.#zoom.take(-event.deltaY, event.deltaMode, event.timeStamp);
      if (steps !== 0) this.#lanes.zoom(steps > 0 ? 'in' : 'out');
      return;
    }
    const sideways = Math.abs(event.deltaX) > Math.abs(event.deltaY);
    const delta = sideways ? event.deltaX : upDownScrolls || event.shiftKey ? event.deltaY : 0;
    if (delta === 0) return;
    event.preventDefault();
    const steps = this.#scroll.take(delta, event.deltaMode, event.timeStamp);
    if (steps !== 0) this.#lanes.scrollTo(Math.round(this.#lanes.first()) + steps);
  }
}
