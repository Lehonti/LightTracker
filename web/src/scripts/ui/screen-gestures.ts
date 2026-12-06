import type { Message } from '../../lib/app/state.ts';
import type { Lanes } from './channel-strip.ts';
import type { LaneWheel } from './wheel.ts';

const LONG_PRESS_MS = 500;
const DRAG_PX = 6;
const PINCH_RATIO = 1.25;

interface Press {
  readonly pointer: number;
  readonly x: number;
  readonly first: number;
  readonly channel: number | undefined;
  moved: boolean;
  soloed: boolean;
}

export function listenForGestures(canvas: HTMLCanvasElement, lanes: Lanes, send: (message: Message) => void, wheel: LaneWheel): void {
  const pointers = new Map<number, { readonly x: number; readonly y: number }>();
  let press: Press | undefined;
  let longPress: ReturnType<typeof setTimeout> | undefined;
  let pinch: number | undefined;
  let toggles: readonly (number | undefined)[] = [];

  function capAt(clientX: number, clientY: number): number | undefined {
    const layout = lanes.layout();
    if (layout === undefined) return undefined;
    const box = canvas.getBoundingClientRect();
    if (clientY - box.top > layout.headerHeight) return undefined;
    const x = clientX - box.left;
    return layout.lanes.find((lane) => x >= lane.x && x < lane.x + lane.w)?.channel;
  }

  function spread(): number {
    const [a, b] = [...pointers.values()];
    return a === undefined || b === undefined ? 0 : Math.hypot(a.x - b.x, a.y - b.y);
  }

  function endPress(): void {
    press = undefined;
    clearTimeout(longPress);
    longPress = undefined;
  }

  canvas.addEventListener('pointerdown', (event) => {
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    canvas.setPointerCapture(event.pointerId);
    if (pointers.size === 2) {
      endPress();
      pinch = spread();
      return;
    }
    if (pointers.size > 2) return;
    const channel = capAt(event.clientX, event.clientY);
    const begun: Press = { pointer: event.pointerId, x: event.clientX, first: lanes.first(), channel, moved: false, soloed: false };
    press = begun;
    if (event.pointerType !== 'mouse' && channel !== undefined) {
      longPress = setTimeout(() => {
        if (press !== begun || begun.moved) return;
        begun.soloed = true;
        send({ kind: 'channelSoloed', channel });
      }, LONG_PRESS_MS);
    }
  });

  canvas.addEventListener('pointermove', (event) => {
    if (!pointers.has(event.pointerId)) return;
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (pinch !== undefined) {
      const now = spread();
      if (now >= pinch * PINCH_RATIO || now <= pinch / PINCH_RATIO) {
        lanes.zoom(now > pinch ? 'in' : 'out');
        pinch = now;
      }
      return;
    }
    const layout = lanes.layout();
    if (press?.pointer !== event.pointerId || layout === undefined) return;
    const dx = event.clientX - press.x;
    if (Math.abs(dx) > DRAG_PX && !press.moved) {
      press.moved = true;
      clearTimeout(longPress);
    }
    if (press.moved) lanes.scrollTo(press.first - dx / (layout.lanes[0]?.w ?? 100));
  });

  canvas.addEventListener('pointerup', (event) => {
    pointers.delete(event.pointerId);
    if (pinch !== undefined) {
      if (pointers.size < 2) pinch = undefined;
      return;
    }
    const ended = press;
    if (ended?.pointer !== event.pointerId) return;
    endPress();
    if (ended.moved || ended.soloed || ended.channel === undefined) return;
    toggles = [toggles.at(-1), ended.channel];
    send({ kind: 'channelToggled', channel: ended.channel });
  });

  canvas.addEventListener('pointercancel', (event) => {
    pointers.delete(event.pointerId);
    if (pointers.size < 2) pinch = undefined;
    if (press?.pointer === event.pointerId) endPress();
  });

  // Require both preceding clicks to hit this same cap so quick clicks on adjacent caps stay mutes.
  canvas.addEventListener('dblclick', (event) => {
    const channel = capAt(event.clientX, event.clientY);
    if (channel !== undefined && toggles.length === 2 && toggles.every((toggled) => toggled === channel)) send({ kind: 'channelSoloed', channel });
    toggles = [];
  });

  // Suppress touch context menu during long-press solo.
  canvas.addEventListener('contextmenu', (event) => { if (press !== undefined) event.preventDefault(); });
  canvas.addEventListener('wheel', (event) => { wheel.over(event, false); }, { passive: false });
}
