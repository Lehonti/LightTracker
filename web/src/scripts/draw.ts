// Zero-allocation hot path (60 fps): V8 heap-boxes fractional numbers across uninlined canvas calls (~24 B/fillText in
// Chromium), so pass only integers and pre-allocated strings, styles, gradients, and scope buffers.
import type { ChannelView, EngineView } from '../lib/engine/protocol.ts';
import type { CellWords, Module } from '../lib/module.ts';
import { cellAt, cellTexts, columnsOf, COLUMNS, HAS_NOTE, type CellColumns, type CellTexts, type Detail } from '../lib/view/cells.ts';
import { cssColor, type Color } from '../lib/view/color.ts';
import { settleGlow } from '../lib/view/glow.ts';
import { laneLayout, type LaneLayout, type Rect, type Zoom } from '../lib/view/lanes.ts';
import { scopeOf } from '../lib/view/scope.ts';
import { hex2 } from '../lib/view/text.ts';
import { seekRow, type RowCursor, type SongSpan } from '../lib/view/timeline.ts';

export interface Palette {
  readonly ground: Color;
  readonly glass: Color;
  readonly glassEdge: Color;
  readonly ink: Color;
  readonly inkDim: Color;
  readonly inkMuted: Color;
  readonly inkFaint: Color;
  readonly now: Color;
  readonly nowSoft: Color;
  /** Light scheme uses `multiply` glow instead of additive `lighter`. */
  readonly light: boolean;
}

export interface FontMetrics {
  readonly family: string;
  readonly fontPx: number;
  readonly charWidth: number;
}

interface Frame {
  readonly module: Module;
  readonly words: CellWords;
  readonly view: EngineView;
  readonly muted: readonly number[];
  readonly solo: number | undefined;
  readonly firstLane: number;
  readonly zoom: Zoom;
  readonly loops: boolean;
  readonly song: SongSpan;
  readonly row: number;
  readonly now: number;
  // False when paused/stopped/ended even if view still holds non-zero voice levels.
  readonly sounding: boolean;
}

const HEX = Array.from({ length: 256 }, (_, value) => hex2(value));
const PATTERN_TAGS = HEX.map((digits) => `P${digits}`);
// Parser caps modules at 64 channels.
const CHANNEL_NUMBERS = Array.from({ length: 64 }, (_, channel) => String(channel + 1).padStart(2, '0'));

function entry(table: readonly string[], index: number): string {
  const found = table[index];
  if (found === undefined) throw new Error(`no label for ${index}: the module is outside what the parser admits`);
  return found;
}

// Trace paths in 1/16 px so integer coords keep subpixel precision.
const SUB = 16;
const UNIT = 1 / SUB;
const GLASS_RADIUS = 6;
/** Discrete glow/scope intensity levels (0 = off, STRENGTHS = full). */
export const STRENGTHS = 16;
// Few voices exceed ~0.5 full scale; maps 1/GLOW_GAIN to max strength.
const GLOW_GAIN = 1.8;
function strengthOf(glow: number): number {
  return Math.min(STRENGTHS, Math.round(glow * GLOW_GAIN * STRENGTHS));
}
const GLOW_PEAK = { dark: 0.42, light: 0.3 } as const;
const PLAYED = 0.78;
const MUTED = 0.65;
const PLAYED_MUTED = 0.58;
const SCOPE_GAIN = 1.1;
const FADE_TOP_ROWS = 1.5;
const FADE_BOTTOM_ROWS = 3;
const SMALL_EMS = 0.75;
const GLOW_ROWS = 2;
const GLOW_STOPS = [-4.5, -3, -2.25, -1.5, -1, -0.5, 0, 0.5, 1, 1.5, 2.25, 3, 4.5] as const;

interface Dims {
  readonly coming: string;
  readonly played: string;
  readonly muted: string;
  readonly playedMuted: string;
}

function dimsOf(color: Color, opacity: number): Dims {
  return {
    coming: cssColor(color, opacity),
    played: cssColor(color, opacity * PLAYED),
    muted: cssColor(color, opacity * MUTED),
    playedMuted: cssColor(color, opacity * PLAYED_MUTED),
  };
}

function dimmed(dims: Dims, played: boolean, muted: boolean): string {
  if (played) return muted ? dims.playedMuted : dims.played;
  return muted ? dims.muted : dims.coming;
}

interface Inks {
  readonly ground: string;
  readonly glass: string;
  readonly band: string;
  readonly now: string;
  readonly note: Dims;
  readonly data: Dims;
  readonly dot: Dims;
  readonly bandCell: Dims;
  readonly beatNumber: Dims;
  readonly rowNumber: Dims;
  readonly patternRule: string;
  readonly barRule: string;
  readonly beatRule: string;
  readonly tag: string;
  readonly edge: string;
  readonly mutedEdge: string;
  readonly capWord: string;
  readonly mutedNumber: string;
  readonly rest: string;
  readonly scope: readonly string[];
}

function inksOf(palette: Palette): Inks {
  return {
    ground: cssColor(palette.ground, 1),
    glass: cssColor(palette.glass, 1),
    band: cssColor(palette.nowSoft, 1),
    now: cssColor(palette.now, 1),
    note: dimsOf(palette.ink, 1),
    data: dimsOf(palette.inkDim, 1),
    dot: dimsOf(palette.inkFaint, 1),
    bandCell: dimsOf(palette.now, 1),
    beatNumber: dimsOf(palette.inkDim, 1),
    rowNumber: dimsOf(palette.inkDim, 0.85),
    patternRule: cssColor(palette.inkDim, 0.75),
    barRule: cssColor(palette.inkFaint, 1),
    beatRule: cssColor(palette.inkFaint, 0.5),
    tag: cssColor(palette.inkDim, 1),
    edge: cssColor(palette.glassEdge, 1),
    mutedEdge: cssColor(palette.glassEdge, 0.6),
    capWord: cssColor(palette.inkDim, 1),
    mutedNumber: cssColor(palette.inkMuted, 1),
    rest: cssColor(palette.inkFaint, 0.7),
    scope: Array.from({ length: STRENGTHS + 1 }, (_, strength) => cssColor(palette.now, 0.3 + (0.7 * strength) / STRENGTHS)),
  };
}

interface Gradients {
  readonly glow: readonly CanvasGradient[];
  readonly fadeTopGround: CanvasGradient;
  readonly fadeTopGlass: CanvasGradient;
  readonly fadeBottomGround: CanvasGradient;
  readonly fadeBottomGlass: CanvasGradient;
}

function fade(context: CanvasRenderingContext2D, color: Color, from: number, to: number): CanvasGradient {
  const gradient = context.createLinearGradient(0, from, 0, to);
  gradient.addColorStop(0, cssColor(color, 1));
  gradient.addColorStop(1, cssColor(color, 0));
  return gradient;
}

function glowOf(context: CanvasRenderingContext2D, now: Color, top: number, bottom: number, band: number, row: number, peak: number): CanvasGradient {
  const gradient = context.createLinearGradient(0, top, 0, bottom);
  gradient.addColorStop(0, cssColor(now, 0));
  gradient.addColorStop(1, cssColor(now, 0));
  for (const rows of GLOW_STOPS) {
    const offset = band + rows * row;
    if (offset > 0 && offset < 1) gradient.addColorStop(offset, cssColor(now, peak * Math.exp(-((rows / GLOW_ROWS) ** 2))));
  }
  return gradient;
}

const cellsByModule = new WeakMap<Module, Record<Detail, CellTexts | undefined>>();

function cellsOf(module: Module, words: CellWords, detail: Detail): CellTexts {
  let byDetail = cellsByModule.get(module);
  if (byDetail === undefined) {
    byDetail = { full: undefined, noteInstrument: undefined, note: undefined };
    cellsByModule.set(module, byDetail);
  }
  return (byDetail[detail] ??= cellTexts(module, words, detail));
}

function traceGlass(context: CanvasRenderingContext2D, glass: Rect, inset: number): void {
  const left = (glass.x * SUB + inset) | 0;
  const right = ((glass.x + glass.w) * SUB - inset) | 0;
  const top = (glass.y * SUB + inset) | 0;
  const foot = ((glass.y + glass.h + 1) * SUB) | 0;
  const radius = GLASS_RADIUS * SUB;
  context.beginPath();
  context.moveTo(left, foot);
  context.lineTo(left, top + radius);
  context.arcTo(left, top, left + radius, top, radius);
  context.lineTo(right - radius, top);
  context.arcTo(right, top, right, top + radius, radius);
  context.lineTo(right, foot);
}

export class Painter {
  readonly #context: CanvasRenderingContext2D;
  #layout: LaneLayout | undefined = undefined;
  #width = -1;
  #height = -1;
  #channels = -1;
  #firstLane = -1;
  #zoom: Zoom = 'auto';
  #columns = COLUMNS;
  readonly #dotOffsets = new Int32Array(4);
  #dotSize = 2;
  #scope = new Float32Array(0);
  #faceFamily = '';
  #facePx = -1;
  #font = '';
  #smallFont = '';
  #palette: Palette | undefined = undefined;
  #inks: Inks | undefined = undefined;
  #gradients: Gradients | undefined = undefined;
  #gradientLayout: LaneLayout | undefined = undefined;
  #glowModule: Module | undefined = undefined;
  #glow = new Float32Array(0);
  #glowAt = 0;
  #mutedChannels: readonly number[] = [];
  #strength = new Uint8Array(0);
  #scopeStrength = new Uint8Array(0);
  #muted = new Uint8Array(0);
  readonly #cursor: RowCursor = { order: 0, row: 0, pattern: 0, rows: 0 };

  constructor(context: CanvasRenderingContext2D) {
    this.#context = context;
  }

  /** Paints one frame into a CSS-pixel-scaled context and returns the layout used for hit testing. */
  paint(width: number, height: number, frame: Frame, palette: Palette, metrics: FontMetrics): LaneLayout {
    const context = this.#context;
    const layout = this.#layoutFor(width, height, frame.module.channels, frame.firstLane, frame.zoom, metrics, columnsOf(frame.words));
    const inks = this.#inksFor(palette);
    const gradients = this.#gradientsFor(context, layout, height, palette);
    this.#facesFor(metrics);
    this.#settleGlow(frame, layout);
    const cells = cellsOf(frame.module, frame.words, layout.detail);
    // Integer bounds prevent fractional args reaching canvas calls.
    const right = Math.ceil(width) | 0;
    const bottom = Math.ceil(height) | 0;

    context.save();
    context.globalAlpha = 1;
    context.globalCompositeOperation = 'source-over';
    context.font = this.#font;
    context.fontKerning = 'none';
    context.textAlign = 'left';
    context.textBaseline = 'middle';
    context.fillStyle = inks.ground;
    context.fillRect(0, 0, right, bottom);
    this.#paintGlass(context, layout, inks);
    this.#paintGlow(context, layout, bottom, gradients, palette.light);
    context.fillStyle = inks.band;
    context.fillRect(0, layout.playY, right, layout.rowHeight);
    this.#paintRows(context, layout, right, bottom, frame, cells, inks);
    this.#paintFades(context, layout, bottom, gradients);
    context.fillStyle = inks.now;
    context.fillRect(0, layout.playY, right, 1);
    context.fillRect(0, (layout.playY + layout.rowHeight - 1) | 0, right, 1);
    this.#paintEdges(context, layout, inks);
    this.#paintCaps(context, layout, frame, inks);
    context.restore();
    return layout;
  }

  /** Writes per-channel glow strengths (0..STRENGTHS, 0 if muted) into `into`. Zero-allocation. */
  channelLight(into: Uint8Array): void {
    const muted = this.#mutedChannels;
    for (let channel = 0; channel < into.length; channel++) {
      into[channel] = muted.includes(channel) ? 0 : strengthOf(this.#glow[channel] ?? 0);
    }
  }

  /** Recomputes layout from the last painted frame at `zoom`; throws if called before first paint. */
  layoutAt(zoom: Zoom): LaneLayout {
    const known = this.#layout;
    if (known === undefined) throw new Error('a layout was asked of a painter that has painted nothing');
    return laneLayout(this.#width, this.#height, this.#channels, this.#firstLane, known.charWidth, known.fontPx, zoom, this.#columns.chars);
  }

  #layoutFor(width: number, height: number, channels: number, firstLane: number, zoom: Zoom, metrics: FontMetrics, columns: CellColumns): LaneLayout {
    const first = Math.round(firstLane);
    const known = this.#layout;
    if (
      known !== undefined &&
      this.#width === width &&
      this.#height === height &&
      this.#channels === channels &&
      this.#firstLane === first &&
      this.#zoom === zoom &&
      this.#columns === columns &&
      known.charWidth === metrics.charWidth &&
      known.fontPx === metrics.fontPx
    ) {
      return known;
    }
    const layout = laneLayout(width, height, channels, first, metrics.charWidth, metrics.fontPx, zoom, columns.chars);
    this.#layout = layout;
    this.#columns = columns;
    if (this.#muted.length < layout.lanes.length) {
      this.#strength = new Uint8Array(layout.lanes.length);
      this.#scopeStrength = new Uint8Array(layout.lanes.length);
      this.#muted = new Uint8Array(layout.lanes.length);
    }
    this.#width = width;
    this.#height = height;
    this.#channels = channels;
    this.#firstLane = first;
    this.#zoom = zoom;
    this.#dotSize = Math.max(2, Math.round(metrics.fontPx / 8));
    const groups = columns.groups[layout.detail];
    for (const [group, { start, width: span }] of groups.entries()) {
      this.#dotOffsets[group] = Math.round((start + span / 2) * metrics.charWidth - this.#dotSize / 2);
    }
    const narrowest = Math.min(...layout.lanes.map((lane) => lane.glass.w - 2 * layout.padding));
    const points = Number.isFinite(narrowest) ? Math.max(2, Math.floor(narrowest / 2)) : 2;
    if (this.#scope.length !== points) this.#scope = new Float32Array(points);
    return layout;
  }

  #inksFor(palette: Palette): Inks {
    const known = this.#inks;
    if (known !== undefined && this.#palette === palette) return known;
    const inks = inksOf(palette);
    this.#palette = palette;
    this.#inks = inks;
    this.#gradients = undefined;
    return inks;
  }

  #gradientsFor(context: CanvasRenderingContext2D, layout: LaneLayout, height: number, palette: Palette): Gradients {
    const known = this.#gradients;
    if (known !== undefined && this.#gradientLayout === layout) return known;
    const top = layout.headerHeight;
    const span = Math.max(1, height - top);
    const band = Math.min(1, Math.max(0, (layout.playY + layout.rowHeight / 2 - top) / span));
    const row = layout.rowHeight / span;
    const peak = palette.light ? GLOW_PEAK.light : GLOW_PEAK.dark;
    const fadeTop = top + layout.rowHeight * FADE_TOP_ROWS;
    const fadeBottom = height - layout.rowHeight * FADE_BOTTOM_ROWS;
    const gradients: Gradients = {
      glow: Array.from({ length: STRENGTHS + 1 }, (_, strength) => glowOf(context, palette.now, top, top + span, band, row, (peak * strength) / STRENGTHS)),
      fadeTopGround: fade(context, palette.ground, top, fadeTop),
      fadeTopGlass: fade(context, palette.glass, top, fadeTop),
      fadeBottomGround: fade(context, palette.ground, height, fadeBottom),
      fadeBottomGlass: fade(context, palette.glass, height, fadeBottom),
    };
    this.#gradients = gradients;
    this.#gradientLayout = layout;
    return gradients;
  }

  #facesFor(metrics: FontMetrics): void {
    if (this.#faceFamily === metrics.family && this.#facePx === metrics.fontPx) return;
    this.#faceFamily = metrics.family;
    this.#facePx = metrics.fontPx;
    this.#font = `${metrics.fontPx}px ${metrics.family}`;
    this.#smallFont = `${Math.round(metrics.fontPx * SMALL_EMS)}px ${metrics.family}`;
  }

  // Scope tracks live voice level directly so stopped voices flatten immediately while glow decays.
  #settleGlow(frame: Frame, layout: LaneLayout): void {
    if (this.#glowModule !== frame.module) {
      this.#glowModule = frame.module;
      this.#glow = new Float32Array(frame.module.channels);
      this.#glowAt = frame.now;
    }
    settleGlow(this.#glow, frame.view, frame.muted, frame.sounding, frame.now - this.#glowAt);
    this.#glowAt = frame.now;
    this.#mutedChannels = frame.muted;
    for (let index = 0; index < layout.lanes.length; index++) {
      const channel = layout.lanes[index]?.channel ?? -1;
      const muted = frame.muted.includes(channel);
      const voice = frame.view.channels[channel];
      const level = frame.sounding && voice?.active ? voice.level : 0;
      this.#muted[index] = muted ? 1 : 0;
      this.#strength[index] = muted ? 0 : strengthOf(this.#glow[channel] ?? 0);
      this.#scopeStrength[index] = muted || level <= 0 ? 0 : Math.max(1, Math.min(STRENGTHS, Math.round(level * GLOW_GAIN * STRENGTHS)));
    }
  }

  #paintGlass(context: CanvasRenderingContext2D, layout: LaneLayout, inks: Inks): void {
    context.save();
    context.scale(UNIT, UNIT);
    context.fillStyle = inks.glass;
    for (let index = 0; index < layout.lanes.length; index++) {
      const lane = layout.lanes[index];
      if (lane === undefined) continue;
      traceGlass(context, lane.glass, 0);
      context.fill();
    }
    context.restore();
  }

  #paintGlow(context: CanvasRenderingContext2D, layout: LaneLayout, bottom: number, gradients: Gradients, light: boolean): void {
    context.globalCompositeOperation = light ? 'multiply' : 'lighter';
    for (let index = 0; index < layout.lanes.length; index++) {
      const lane = layout.lanes[index];
      const strength = this.#strength[index] ?? 0;
      const glow = gradients.glow[strength];
      if (lane === undefined || glow === undefined || strength === 0) continue;
      context.fillStyle = glow;
      context.fillRect(lane.glass.x, layout.headerHeight, lane.glass.w, (bottom - layout.headerHeight) | 0);
    }
    context.globalCompositeOperation = 'source-over';
  }

  #paintRows(context: CanvasRenderingContext2D, layout: LaneLayout, right: number, bottom: number, frame: Frame, cells: CellTexts, inks: Inks): void {
    const cursor = this.#cursor;
    const played = Math.floor(frame.row);
    const fraction = frame.row - played;
    const half = layout.rowHeight / 2;
    context.save();
    context.beginPath();
    context.rect(0, layout.headerHeight, right, (bottom - layout.headerHeight) | 0);
    context.clip();
    let top = layout.playY - fraction * layout.rowHeight;
    let there = seekRow(frame.module, frame.view.order, played, 0, frame.loops, cursor, frame.song);
    while (there && top < bottom) {
      const inBand = Math.abs(top - layout.playY) < half;
      this.#paintRow(context, layout, cells, inks, Math.round(top) | 0, inBand, !inBand && top < layout.playY);
      top += layout.rowHeight;
      there = seekRow(frame.module, cursor.order, cursor.row, 1, frame.loops, cursor, frame.song);
    }
    top = layout.playY - (1 + fraction) * layout.rowHeight;
    there = seekRow(frame.module, frame.view.order, played, -1, frame.loops, cursor, frame.song);
    while (there && top + layout.rowHeight > layout.headerHeight) {
      const inBand = Math.abs(top - layout.playY) < half;
      this.#paintRow(context, layout, cells, inks, Math.round(top) | 0, inBand, !inBand && top < layout.playY);
      top -= layout.rowHeight;
      there = seekRow(frame.module, cursor.order, cursor.row, -1, frame.loops, cursor, frame.song);
    }
    context.restore();
  }

  #paintRow(context: CanvasRenderingContext2D, layout: LaneLayout, cells: CellTexts, inks: Inks, rowTop: number, inBand: boolean, played: boolean): void {
    const cursor = this.#cursor;
    const middle = (rowTop + (layout.rowHeight >> 1)) | 0;
    const lanes = layout.lanes;

    const starts = cursor.row === 0;
    if (starts || cursor.row % 4 === 0) {
      context.fillStyle = starts ? inks.patternRule : cursor.row % 16 === 0 ? inks.barRule : inks.beatRule;
      for (let index = 0; index < lanes.length; index++) {
        const lane = lanes[index];
        if (lane !== undefined) context.fillRect((lane.glass.x + 1) | 0, rowTop, (lane.glass.w - 2) | 0, 1);
      }
    }

    const numberX = Math.round(layout.charWidth * 0.5) | 0;
    if (starts) {
      context.font = this.#smallFont;
      context.fillStyle = inBand ? inks.now : inks.tag;
      context.fillText(entry(PATTERN_TAGS, cursor.pattern), numberX, middle);
      context.font = this.#font;
    } else {
      context.fillStyle = inBand ? inks.now : dimmed(cursor.row % 4 === 0 ? inks.beatNumber : inks.rowNumber, played, false);
      context.fillText(entry(HEX, cursor.row), numberX, middle);
    }

    const groups = this.#columns.groups[layout.detail];
    const quiet = (1 << groups.length) - 1;
    const dot = this.#dotSize;
    const dotTop = (middle - (dot >> 1)) | 0;
    for (let index = 0; index < lanes.length; index++) {
      const lane = lanes[index];
      if (lane === undefined) continue;
      const muted = this.#muted[index] === 1;
      const cell = cellAt(cells, cursor.pattern, cursor.row, lane.channel);
      const marks = cell === undefined ? quiet : (cells.marks[cell] ?? quiet);
      context.fillStyle = dimmed(inks.dot, played, muted);
      for (let group = 0; group < groups.length; group++) {
        if ((marks & (1 << group)) !== 0) context.fillRect((lane.textX + (this.#dotOffsets[group] ?? 0)) | 0, dotTop, dot, dot);
      }
      const text = cell === undefined ? '' : (cells.texts[cells.textOf[cell] ?? 0] ?? '');
      if (text.length === 0) continue;
      context.fillStyle = dimmed(inBand ? inks.bandCell : (marks & HAS_NOTE) !== 0 ? inks.note : inks.data, played, muted);
      context.fillText(text, lane.textX, middle);
    }
  }

  #paintFades(context: CanvasRenderingContext2D, layout: LaneLayout, bottom: number, gradients: Gradients): void {
    const top = layout.headerHeight;
    const fadeTop = Math.round(layout.rowHeight * FADE_TOP_ROWS) | 0;
    const fadeBottom = Math.round(layout.rowHeight * FADE_BOTTOM_ROWS) | 0;
    const fadeFrom = (bottom - fadeBottom) | 0;
    const gutter = layout.lanes[0]?.glass.x ?? layout.gutter;
    context.fillStyle = gradients.fadeTopGround;
    context.fillRect(0, top, gutter, fadeTop);
    context.fillStyle = gradients.fadeBottomGround;
    context.fillRect(0, fadeFrom, gutter, fadeBottom);
    for (let index = 0; index < layout.lanes.length; index++) {
      const lane = layout.lanes[index];
      if (lane === undefined) continue;
      context.fillStyle = gradients.fadeTopGlass;
      context.fillRect(lane.glass.x, top, lane.glass.w, fadeTop);
      context.fillStyle = gradients.fadeBottomGlass;
      context.fillRect(lane.glass.x, fadeFrom, lane.glass.w, fadeBottom);
    }
  }

  #paintEdges(context: CanvasRenderingContext2D, layout: LaneLayout, inks: Inks): void {
    context.save();
    context.scale(UNIT, UNIT);
    context.lineWidth = SUB;
    for (let index = 0; index < layout.lanes.length; index++) {
      const lane = layout.lanes[index];
      if (lane === undefined) continue;
      context.strokeStyle = this.#muted[index] === 1 ? inks.mutedEdge : inks.edge;
      // Inset 0.5 px so a 1 px stroke lands on whole pixels.
      traceGlass(context, lane.glass, SUB >> 1);
      context.stroke();
    }
    context.restore();
    context.fillStyle = inks.edge;
    for (let index = 0; index < layout.lanes.length; index++) {
      const lane = layout.lanes[index];
      if (lane !== undefined) context.fillRect((lane.glass.x + 1) | 0, layout.headerHeight, (lane.glass.w - 2) | 0, 1);
    }
  }

  #paintCaps(context: CanvasRenderingContext2D, layout: LaneLayout, frame: Frame, inks: Inks): void {
    const scopeMiddle = (layout.scopeTop + (layout.scopeHeight >> 1)) | 0;
    const instrumentWidth = Math.ceil(2 * layout.charWidth * SMALL_EMS) | 0;
    const mutedWord = layout.roomyCap ? 'MUTED' : 'M';
    const mutedWidth = mutedWord.length * layout.charWidth;
    const soloWord = layout.roomyCap ? 'SOLO' : 'S';
    const soloWidth = Math.ceil(soloWord.length * layout.charWidth * SMALL_EMS) | 0;
    for (let index = 0; index < layout.lanes.length; index++) {
      const lane = layout.lanes[index];
      if (lane === undefined) continue;
      const muted = this.#muted[index] === 1;
      const strength = this.#strength[index] ?? 0;
      const voice = frame.view.channels[lane.channel];
      const left = (lane.glass.x + layout.padding) | 0;
      const span = (lane.glass.w - 2 * layout.padding) | 0;
      context.fillStyle = muted ? inks.mutedNumber : strength > 0 ? inks.now : inks.capWord;
      context.fillText(entry(CHANNEL_NUMBERS, lane.channel), left, layout.capTextY);
      const soloed = lane.channel === frame.solo;
      if (soloed) {
        context.font = this.#smallFont;
        context.fillStyle = inks.capWord;
        context.fillText(soloWord, (left + span - soloWidth) | 0, layout.capTextY);
        context.font = this.#font;
      }
      if (muted) {
        context.fillStyle = inks.capWord;
        context.fillText(mutedWord, (lane.glass.x + Math.floor((lane.glass.w - mutedWidth) / 2)) | 0, scopeMiddle);
        continue;
      }
      if (!soloed && layout.roomyCap && voice?.instrument !== undefined) {
        context.font = this.#smallFont;
        context.fillStyle = inks.capWord;
        context.fillText(entry(HEX, voice.instrument), (left + span - instrumentWidth) | 0, layout.capTextY);
        context.font = this.#font;
      }
      context.fillStyle = inks.rest;
      context.fillRect(left, scopeMiddle, span, 1);
      const scopeStrength = this.#scopeStrength[index] ?? 0;
      if (voice !== undefined && scopeStrength > 0) this.#paintScope(context, layout, frame.module, voice, left, span, scopeMiddle, scopeStrength, inks);
    }
  }

  #paintScope(
    context: CanvasRenderingContext2D,
    layout: LaneLayout,
    module: Module,
    voice: ChannelView,
    left: number,
    span: number,
    middle: number,
    strength: number,
    inks: Inks,
  ): void {
    const scope = this.#scope;
    scopeOf(module, voice, scope);
    const points = scope.length;
    const reach = Math.max(1, (layout.scopeHeight >> 1) - 1);
    const stride = span / (points - 1);
    context.save();
    context.scale(UNIT, UNIT);
    context.beginPath();
    for (let point = 0; point < points; point++) {
      const value = Math.max(-1, Math.min(1, (scope[point] ?? 0) * SCOPE_GAIN));
      const x = ((left + point * stride) * SUB + 0.5) | 0;
      const y = ((middle + 0.5 - value * reach) * SUB + 0.5) | 0;
      if (point === 0) context.moveTo(x, y);
      else context.lineTo(x, y);
    }
    context.strokeStyle = inks.scope[strength] ?? inks.now;
    context.lineWidth = SUB + (SUB >> 1);
    context.lineJoin = 'round';
    context.stroke();
    context.restore();
  }
}
