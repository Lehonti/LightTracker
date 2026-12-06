import { actionOf, STRIP_KEYS, type StripAction } from '../../lib/app/keys.ts';
import type { AppState, Message, Solo } from '../../lib/app/state.ts';
import type { Module } from '../../lib/module.ts';
import { unreachable } from '../../lib/result.ts';
import type { LaneLayout } from '../../lib/view/lanes.ts';
import { STRENGTHS } from '../draw.ts';
import { attribute, type Dom } from './dom.ts';
import { pressOf } from './press.ts';
import type { LaneWheel } from './wheel.ts';

export interface Lanes {
  layout(): LaneLayout | undefined;
  /** First visible channel; may be fractional during a drag. */
  first(): number;
  /** Clamped to song bounds; may be fractional during a drag (rounded on paint). */
  scrollTo(first: number): void;
  canZoom(direction: 'in' | 'out'): boolean;
  zoom(direction: 'in' | 'out'): void;
}

// Precomputed CSS values to avoid per-frame string allocations.
const LIGHTS = Array.from({ length: STRENGTHS + 1 }, (_, strength) => String(strength / STRENGTHS));

function lightAt(strength: number): string {
  const light = LIGHTS[strength];
  if (light === undefined) throw new Error(`no light for strength ${strength}: the painter gives 0 to ${STRENGTHS}`);
  return light;
}

const HOLD_MS = 400;
const REPEAT_MS = 80;
const DRAG_PX = 4;

// Use aria-disabled rather than disabled: disabling a focused button drops focus.
function isDisabled(button: HTMLButtonElement): boolean {
  return button.getAttribute('aria-disabled') === 'true';
}

interface Drag {
  readonly pointer: number;
  readonly x: number;
  readonly first: number;
  readonly pitch: number;
  moved: boolean;
  at: number;
}

export class ChannelStrip {
  readonly #dom: Dom;
  readonly #lanes: Lanes;
  readonly #readLight: (into: Uint8Array) => void;
  readonly #send: (message: Message) => void;
  #module: Module | undefined;
  #segments: readonly HTMLElement[] = [];
  #muteButtons: readonly HTMLButtonElement[] = [];
  #soloButtons: readonly HTMLButtonElement[] = [];
  #levels = new Uint8Array(0);
  #shown = new Uint8Array(0);
  #muted: readonly number[] = [];
  #solo: Solo | undefined;
  #layout: LaneLayout | undefined;
  #drag: Drag | undefined;
  #hold: ReturnType<typeof setTimeout> | undefined;

  constructor(
    dom: Dom,
    lanes: Lanes,
    wheel: LaneWheel,
    readLight: (into: Uint8Array) => void,
    send: (message: Message) => void,
  ) {
    this.#dom = dom;
    this.#lanes = lanes;
    this.#readLight = readLight;
    this.#send = send;
    this.#arrow(dom.lanesLeft, -1);
    this.#arrow(dom.lanesRight, 1);
    for (const [button, direction] of [[dom.zoomOut, 'out'], [dom.zoomIn, 'in']] as const) {
      button.addEventListener('click', () => { if (!isDisabled(button)) lanes.zoom(direction); });
    }
    const track = dom.lanesTrack;
    track.addEventListener('pointerdown', (event) => { this.#press(event); });
    track.addEventListener('pointermove', (event) => { this.#move(event); });
    track.addEventListener('pointerup', (event) => { this.#release(event, true); });
    track.addEventListener('pointercancel', (event) => { this.#release(event, false); });
    track.addEventListener('keydown', (event) => {
      const action = actionOf([STRIP_KEYS], pressOf(event));
      const layout = lanes.layout();
      if (action === undefined || layout === undefined) return;
      // Consume arrows while focused so page-level order shortcuts don't fire.
      event.preventDefault();
      event.stopPropagation();
      this.#act(action, layout);
    });
    dom.channels.addEventListener('wheel', (event) => { wheel.over(event, true); }, { passive: false });
  }

  render(state: AppState): void {
    const player = state.player;
    const isReady = player.kind === 'ready';
    const ready = String(isReady);
    if (this.#dom.channels.dataset['ready'] !== ready) this.#dom.channels.dataset['ready'] = ready;
    if (this.#dom.channelControls.hidden !== !isReady) this.#dom.channelControls.hidden = !isReady;
    if (player.kind !== 'ready') return;
    const { module, muted, solo } = player.song;
    const built = module !== this.#module;
    if (built) this.#build(module);
    if (muted !== this.#muted || solo !== this.#solo) this.#mark(muted, solo, !built);
  }

  frame(layout: LaneLayout): void {
    if (layout !== this.#layout) this.#place(layout);
    const levels = this.#levels;
    const shown = this.#shown;
    this.#readLight(levels);
    for (let channel = 0; channel < levels.length; channel++) {
      const level = levels[channel] ?? 0;
      if (level === shown[channel]) continue;
      shown[channel] = level;
      this.#segments[channel]?.style.setProperty('--light', lightAt(level));
    }
  }

  #build(module: Module): void {
    this.#module = module;
    const segments = Array.from({ length: module.channels }, () => {
      const segment = document.createElement('span');
      segment.className = 'segment';
      return segment;
    });
    this.#dom.lanesSegments.replaceChildren(...segments);
    this.#segments = segments;
    const muteButtons: HTMLButtonElement[] = [];
    const soloButtons: HTMLButtonElement[] = [];
    const pairs = Array.from({ length: module.channels }, (_, channel) => {
      const num = String(channel + 1).padStart(2, '0');
      const pair = document.createElement('span');
      pair.className = 'channel-pair';
      const mute = document.createElement('button');
      mute.type = 'button';
      mute.className = 'channel-btn';
      mute.textContent = `CH ${num} Mute`;
      mute.setAttribute('aria-pressed', 'false');
      mute.addEventListener('click', () => { this.#send({ kind: 'channelToggled', channel }); });
      const solo = document.createElement('button');
      solo.type = 'button';
      solo.className = 'channel-btn';
      solo.textContent = `CH ${num} Solo`;
      solo.setAttribute('aria-pressed', 'false');
      solo.addEventListener('click', () => { this.#send({ kind: 'channelSoloed', channel }); });
      muteButtons.push(mute);
      soloButtons.push(solo);
      pair.append(mute, solo);
      return pair;
    });
    this.#dom.channelControls.replaceChildren(...pairs);
    this.#dom.channelStatus.textContent = '';
    this.#muteButtons = muteButtons;
    this.#soloButtons = soloButtons;
    this.#levels = new Uint8Array(module.channels);
    this.#shown = new Uint8Array(module.channels);
    this.#dom.lanesTrack.style.setProperty('--channels', String(module.channels));
    this.#mark([], undefined, false);
    this.#layout = undefined;
  }

  #mark(muted: readonly number[], solo: Solo | undefined, announce: boolean): void {
    const prevMuted = this.#muted;
    const prevSolo = this.#solo;
    this.#muted = muted;
    this.#solo = solo;
    for (const [channel, segment] of this.#segments.entries()) {
      const isMuted = muted.includes(channel);
      const isSolo = solo?.channel === channel;
      segment.dataset['muted'] = String(isMuted);
      segment.dataset['solo'] = String(isSolo);
      segment.title = `Channel ${channel + 1}${isSolo ? ', solo' : ''}${isMuted ? ', muted' : ''}`;
      const muteBtn = this.#muteButtons[channel];
      if (muteBtn !== undefined) attribute(muteBtn, 'aria-pressed', String(isMuted));
      const soloBtn = this.#soloButtons[channel];
      if (soloBtn !== undefined) attribute(soloBtn, 'aria-pressed', String(isSolo));
    }
    if (!announce) return;
    if (solo?.channel !== prevSolo?.channel) {
      this.#dom.channelStatus.textContent =
        solo !== undefined ? `Channel ${solo.channel + 1} soloed` : 'Channel solo cleared';
      return;
    }
    const added = muted.filter((ch) => !prevMuted.includes(ch));
    const removed = prevMuted.filter((ch) => !muted.includes(ch));
    if (added.length === 1 && removed.length === 0 && added[0] !== undefined) {
      this.#dom.channelStatus.textContent = `Channel ${added[0] + 1} muted`;
    } else if (removed.length === 1 && added.length === 0 && removed[0] !== undefined) {
      this.#dom.channelStatus.textContent = `Channel ${removed[0] + 1} unmuted`;
    } else if (added.length > 0 || removed.length > 0) {
      this.#dom.channelStatus.textContent = muted.length === 0 ? 'All channels unmuted' : `${muted.length} channels muted`;
    }
  }

  #place(layout: LaneLayout): void {
    this.#layout = layout;
    const track = this.#dom.lanesTrack;
    const shown = layout.lanes.length;
    const channels = layout.maxFirstLane + shown;
    track.style.setProperty('--shown', String(shown));
    if (this.#drag?.moved !== true) track.style.setProperty('--first', String(layout.firstLane));
    attribute(track, 'aria-valuemax', String(layout.maxFirstLane + 1));
    attribute(track, 'aria-valuenow', String(layout.firstLane + 1));
    attribute(track, 'aria-valuetext', `channels ${layout.firstLane + 1} to ${layout.firstLane + shown} of ${channels}`);
    for (const [channel, segment] of this.#segments.entries()) {
      const onScreen = String(channel >= layout.firstLane && channel < layout.firstLane + shown);
      if (segment.dataset['shown'] !== onScreen) segment.dataset['shown'] = onScreen;
    }
    attribute(this.#dom.lanesLeft, 'aria-disabled', String(layout.firstLane <= 0));
    attribute(this.#dom.lanesRight, 'aria-disabled', String(layout.firstLane >= layout.maxFirstLane));
    attribute(this.#dom.zoomOut, 'aria-disabled', String(!this.#lanes.canZoom('out')));
    attribute(this.#dom.zoomIn, 'aria-disabled', String(!this.#lanes.canZoom('in')));
  }

  #act(action: StripAction, layout: LaneLayout): void {
    const first = Math.round(this.#lanes.first());
    switch (action.kind) {
      case 'lanes':
        this.#lanes.scrollTo(first + action.step);
        return;
      case 'screens':
        this.#lanes.scrollTo(first + action.step * layout.lanes.length);
        return;
      case 'end':
        this.#lanes.scrollTo(action.which === 'first' ? 0 : layout.maxFirstLane);
        return;
      default:
        unreachable(action);
    }
  }

  // Pointerdown drives mouse press/hold; keyboard click (detail === 0) steps once.
  #arrow(button: HTMLButtonElement, step: -1 | 1): void {
    button.addEventListener('pointerdown', (event) => {
      if (event.button !== 0 || isDisabled(button)) return;
      this.#stopHold();
      if (this.#stepBy(step)) this.#hold = setTimeout(() => { this.#repeat(step); }, HOLD_MS);
    });
    for (const end of ['pointerup', 'pointercancel', 'pointerleave'] as const) button.addEventListener(end, () => { this.#stopHold(); });
    button.addEventListener('click', (event) => { if (event.detail === 0 && !isDisabled(button)) this.#stepBy(step); });
  }

  #repeat(step: -1 | 1): void {
    this.#hold = this.#stepBy(step) ? setTimeout(() => { this.#repeat(step); }, REPEAT_MS) : undefined;
  }

  #stopHold(): void {
    clearTimeout(this.#hold);
    this.#hold = undefined;
  }

  #stepBy(step: -1 | 1): boolean {
    const layout = this.#lanes.layout();
    if (layout === undefined) return false;
    const next = Math.round(this.#lanes.first()) + step;
    if (next < 0 || next > layout.maxFirstLane) return false;
    this.#lanes.scrollTo(next);
    return true;
  }

  #rail(): { readonly left: number; readonly pitch: number } | undefined {
    const first = this.#segments[0]?.getBoundingClientRect();
    const last = this.#segments.at(-1)?.getBoundingClientRect();
    if (first === undefined || last === undefined) return undefined;
    const count = this.#segments.length;
    const pitch = count > 1 ? (last.left - first.left) / (count - 1) : first.width;
    return { left: first.left, pitch: pitch > 0 ? pitch : 1 };
  }

  #press(event: PointerEvent): void {
    const rail = this.#rail();
    if (event.button !== 0 || rail === undefined) return;
    this.#dom.lanesTrack.setPointerCapture(event.pointerId);
    const first = this.#lanes.first();
    this.#drag = { pointer: event.pointerId, x: event.clientX, first, pitch: rail.pitch, moved: false, at: first };
  }

  #move(event: PointerEvent): void {
    const drag = this.#drag;
    const layout = this.#lanes.layout();
    if (drag?.pointer !== event.pointerId || layout === undefined) return;
    const dx = event.clientX - drag.x;
    if (!drag.moved && Math.abs(dx) < DRAG_PX) return;
    drag.moved = true;
    drag.at = Math.min(Math.max(drag.first + dx / drag.pitch, 0), layout.maxFirstLane);
    this.#dom.lanesTrack.style.setProperty('--first', String(drag.at));
    this.#lanes.scrollTo(drag.at);
  }

  #release(event: PointerEvent, completed: boolean): void {
    const drag = this.#drag;
    if (drag?.pointer !== event.pointerId) return;
    this.#drag = undefined;
    this.#layout = undefined;
    if (drag.moved || !completed) {
      this.#lanes.scrollTo(Math.round(drag.at));
      return;
    }
    const layout = this.#lanes.layout();
    const rail = this.#rail();
    if (layout === undefined || rail === undefined) return;
    const channels = this.#segments.length;
    const channel = Math.min(Math.max(Math.floor((event.clientX - rail.left) / rail.pitch), 0), channels - 1);
    this.#lanes.scrollTo(channel - Math.floor((layout.lanes.length - 1) / 2));
  }
}
