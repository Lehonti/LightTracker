// Single inline loop into a caller-owned buffer: V8 heap-boxes fractional numbers across uninlined calls (~1 KB/frame in Chromium).
import type { ChannelView } from '../engine/protocol.ts';
import {
  hasActiveLoop,
  MIDDLE_C_RATE,
  OPL_MIDDLE_C_HZ,
  OPL_MULT2,
  oplWaveStep,
  type Module,
  type Sample,
} from '../module.ts';
import { unreachable } from '../result.ts';

const SCOPE_WINDOW_FRAMES = 700;

const OPL_SCOPE_RATIO = OPL_MIDDLE_C_HZ / MIDDLE_C_RATE;
const OPL_MULT2_TABLE = Int32Array.from(OPL_MULT2);
const OPL_WAVE_TABLE = (() => {
  const table = new Float64Array(8 * 1024);
  for (let ws = 0; ws < 8; ws++) {
    for (let step = 0; step < 1024; step++) {
      table[(ws << 10) | step] = oplWaveStep(ws, step);
    }
  }
  return table;
})();

function readOplScope(opl: Uint8Array, reading: Reading, out: Float32Array): void {
  const points = out.length;
  if (points === 0) return;
  if (!Number.isFinite(reading.step) || !(reading.step > 0) || !Number.isFinite(reading.level) || !(reading.level > 0)) {
    out.fill(0);
    return;
  }
  const cycleStep = (reading.step * OPL_SCOPE_RATIO * SCOPE_WINDOW_FRAMES) / points;
  if (!Number.isFinite(cycleStep) || !(cycleStep > 0)) {
    out.fill(0);
    return;
  }
  const modMult = (OPL_MULT2_TABLE[(opl[0] ?? 0) & 0x0f] ?? 2) * 0.5;
  const carMult = (OPL_MULT2_TABLE[(opl[1] ?? 0) & 0x0f] ?? 2) * 0.5;
  const modAmp = 2 ** (-((opl[2] ?? 0) & 0x3f) / 8);
  const modWs = (opl[8] ?? 0) & 7;
  const carWs = (opl[9] ?? 0) & 7;
  const additive = ((opl[10] ?? 0) & 1) !== 0;
  const level = reading.level > 1 ? 1 : reading.level;
  const scale = additive ? 0.5 * level : level;
  let start = 0;
  let end = points;
  let previous = 0;
  let basePhase = 0;
  for (let point = 0; point < end; point++) {
    const modPhase = basePhase * modMult;
    const modStep = ((modPhase - Math.floor(modPhase)) * 1024) | 0;
    const mod = (OPL_WAVE_TABLE[(modWs << 10) | (modStep & 1023)] ?? 0) * modAmp;
    const carPhase = basePhase * carMult + (additive ? 0 : mod * 4);
    const carStep = ((carPhase - Math.floor(carPhase)) * 1024) | 0;
    const car = OPL_WAVE_TABLE[(carWs << 10) | (carStep & 1023)] ?? 0;
    const raw = (additive ? mod + car : car) * scale;
    const value = raw < -1 ? -1 : raw > 1 ? 1 : raw;
    basePhase += cycleStep;
    if (basePhase >= 1) basePhase -= Math.floor(basePhase);
    if (point < points) {
      out[point] = value;
      if (start === 0 && point > 0 && previous < 0 && value >= 0) {
        start = point;
        end = point + points;
      }
    } else {
      if (point === points) out.copyWithin(0, start, points);
      out[point - start] = value;
    }
    previous = value;
  }
}

type Reading = Pick<ChannelView, 'position' | 'step' | 'level'>;

// Linear interpolation reads the stored next frame even at loop end; ping-pong turn reads loopStart + loopLength.
function readScope(sample: Sample, reading: Reading, out: Float32Array | Float64Array): void {
  const points = out.length;
  const data = sample.data;
  const frames = data.length;
  const activeLoop = hasActiveLoop(sample.loop) ? sample.loop : undefined;
  const loopKind = activeLoop?.kind ?? 'none';
  const loopStart = activeLoop?.start ?? 0;
  const loopLength = activeLoop?.length ?? 0;
  const loopEnd = loopStart + loopLength;
  // Keep product before division.
  const stride = (reading.step * SCOPE_WINDOW_FRAMES) / points;
  // First pass finds rising zero crossing; tail pass fills shifted remainder; `previous` stays f64.
  let start = 0;
  let end = points;
  let previous = 0;
  for (let point = 0; point < end; point++) {
    let at = reading.position + point * stride;
    switch (loopKind) {
      case 'none':
        break;
      case 'forward':
        if (at >= loopEnd) at = loopStart + ((at - loopEnd) % loopLength);
        break;
      case 'pingpong':
        if (at >= loopEnd) {
          const phase = (at - loopStart) % (2 * loopLength);
          at = loopStart + (phase < loopLength ? phase : 2 * loopLength - phase);
        }
        break;
      default:
        unreachable(loopKind);
    }
    const frame = Math.floor(at);
    let value = 0;
    if (frame >= 0 && frame < frames) {
      const here = data[frame] ?? 0;
      // Bounds-checked: OOB typed-array reads trigger V8 deopt that heap-boxes all reads.
      const next = frame + 1 < frames ? (data[frame + 1] ?? here) : here;
      value = here + (next - here) * (at - frame);
    }
    value *= reading.level;
    if (point < points) {
      out[point] = value;
      if (start === 0 && point > 0 && previous < 0 && value >= 0) {
        start = point;
        end = point + points;
      }
    } else {
      if (point === points) out.copyWithin(0, start, points);
      out[point - start] = value;
    }
    previous = value;
  }
}

/** Sample amplitude at fractional frame `position` with loop folding and linear interpolation. */
export function sampleAt(sample: Sample, position: number): number {
  const out = new Float64Array(1);
  readScope(sample, { position, step: 0, level: 1 }, out);
  return out[0] ?? 0;
}

/** Fills caller-owned `scope` with level-scaled waveform locked to first rising zero crossing (or zeros if silent/missing). Zero-allocation. */
export function scopeOf(module: Module, channel: ChannelView, scope: Float32Array): void {
  const sample =
    channel.instrument === undefined || channel.sampleIndex === undefined
      ? undefined
      : module.instruments[channel.instrument - 1]?.samples[channel.sampleIndex];
  if (sample === undefined || !channel.active || !Number.isFinite(channel.level) || !(channel.level > 0)) {
    scope.fill(0);
    return;
  }
  if (sample.opl !== undefined) {
    readOplScope(sample.opl, channel, scope);
    return;
  }
  readScope(sample, channel, scope);
}
