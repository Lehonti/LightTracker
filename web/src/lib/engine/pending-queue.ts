// Coalesces pre-worklet ToEngine messages to bounded slots (latest per category, <= MAX_MUTE_CHANNELS mutes).
import { unreachable } from '../result.ts';
import type { ToEngine } from './protocol.ts';

const MAX_MUTE_CHANNELS = 64;

export class PendingEngineQueue {
  #loadOrUnload: Extract<ToEngine, { readonly kind: 'load' | 'unload' }> | undefined;
  #mode: Extract<ToEngine, { readonly kind: 'mode' }> | undefined;
  #seek: Extract<ToEngine, { readonly kind: 'seek' | 'seekTime' }> | undefined;
  #transport: Extract<ToEngine, { readonly kind: 'play' | 'pause' }> | undefined;
  #stereoSeparation: Extract<ToEngine, { readonly kind: 'stereoSeparation' }> | undefined;
  #interpolation: Extract<ToEngine, { readonly kind: 'interpolation' }> | undefined;
  #modFilter: Extract<ToEngine, { readonly kind: 'modFilter' }> | undefined;
  readonly #mutes = new Map<number, boolean>();

  push(message: ToEngine): void {
    switch (message.kind) {
      case 'load':
      case 'unload':
        this.#loadOrUnload = message;
        this.#mode = undefined;
        this.#seek = undefined;
        this.#transport = undefined;
        this.#mutes.clear();
        return;
      case 'mode':
        this.#mode = message;
        return;
      case 'seek':
      case 'seekTime':
        this.#seek = message;
        return;
      case 'play':
      case 'pause':
        this.#transport = message;
        return;
      case 'mute':
        if (Number.isInteger(message.channel) && message.channel >= 0 && message.channel < MAX_MUTE_CHANNELS) {
          this.#mutes.set(message.channel, message.muted);
        }
        return;
      case 'stereoSeparation':
        this.#stereoSeparation = message;
        return;
      case 'interpolation':
        this.#interpolation = message;
        return;
      case 'modFilter':
        this.#modFilter = message;
        return;
      default:
        unreachable(message);
    }
  }

  clear(): void {
    this.#loadOrUnload = undefined;
    this.#mode = undefined;
    this.#seek = undefined;
    this.#transport = undefined;
    this.#stereoSeparation = undefined;
    this.#interpolation = undefined;
    this.#modFilter = undefined;
    this.#mutes.clear();
  }

  /** Returns coalesced messages in apply order (settings, load, mode, mutes, seek, transport) and clears the queue. */
  drain(): ToEngine[] {
    const out: ToEngine[] = [];
    if (this.#stereoSeparation !== undefined) out.push(this.#stereoSeparation);
    if (this.#interpolation !== undefined) out.push(this.#interpolation);
    if (this.#modFilter !== undefined) out.push(this.#modFilter);
    if (this.#loadOrUnload !== undefined) out.push(this.#loadOrUnload);
    if (this.#mode !== undefined) out.push(this.#mode);
    const channels = [...this.#mutes.keys()].toSorted((a, b) => a - b);
    for (const channel of channels) {
      const muted = this.#mutes.get(channel);
      if (muted !== undefined) out.push({ kind: 'mute', channel, muted });
    }
    if (this.#seek !== undefined) out.push(this.#seek);
    if (this.#transport !== undefined) out.push(this.#transport);
    this.clear();
    return out;
  }
}
