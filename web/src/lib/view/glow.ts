import type { EngineView } from '../engine/protocol.ts';

const ATTACK_MS = 12;
const RELEASE_MS = 150;
// Cap tab-backgrounded gaps so glow settles smoothly rather than snapping.
const LONGEST_STEP_MS = 250;

/** Smoothly approaches each channel's voice level (0..1, or 0 when paused/idle/muted) over `stepMs` (clamped to 0..250 ms). Zero-allocation. */
export function settleGlow(glow: Float32Array, view: EngineView, muted: readonly number[], sounding: boolean, stepMs: number): void {
  const step = Math.min(LONGEST_STEP_MS, Math.max(0, stepMs));
  const rise = 1 - Math.exp(-step / ATTACK_MS);
  const fall = 1 - Math.exp(-step / RELEASE_MS);
  for (let channel = 0; channel < glow.length; channel++) {
    const voice = view.channels[channel];
    const level = sounding && voice?.active && !muted.includes(channel) ? Math.min(1, Math.max(0, voice.level)) : 0;
    const now = glow[channel] ?? 0;
    glow[channel] = now + (level - now) * (level > now ? rise : fall);
  }
}
