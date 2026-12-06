import { unreachable } from '../result.ts';
import { DETAILS_RICHEST_FIRST, type Detail } from './cells.ts';

const PHONE_WIDTH = 600;

/** Font size in CSS px for canvas width. */
export function fontPxFor(width: number): number {
  return width < PHONE_WIDTH ? 18 : width < 1100 ? 22 : 24;
}

const ROW_EMS = 1.1;
const GUTTER_CHARS = 3.4;
const GAP_CHARS = 0.5;
const PADDING_CHARS = 0.5;
const CAP_ROWS_WIDE = 3.4;
const CAP_ROWS_PHONE = 2.6;
const PLAY_SHARE = 0.3;
// 'auto' picks the richest detail fitting up to 8 lanes.
const LANES_WANTED = 8;
// Explicit zoom degrades if fewer than 3 lanes fit (e.g. phone in wide fallback font).
const LANES_LEAST = 3;

/** 'auto' fits up to 8 lanes at the richest detail; explicit Detail degrades if <3 lanes fit. */
export type Zoom = 'auto' | Detail;

const ZOOMS = ['auto', ...DETAILS_RICHEST_FIRST] as const satisfies readonly Zoom[];

/** Returns undefined for unknown values (forward-compatible with persisted zooms). */
export function parseZoom(word: string): Zoom | undefined {
  return ZOOMS.find((zoom) => zoom === word);
}
// Fits 'MUTED' or '01 1F'.
const ROOMY_CAP_CHARS = 5;

export interface Rect {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}

interface Lane {
  readonly channel: number;
  // Hit-test slot (glass + gap).
  readonly x: number;
  readonly w: number;
  readonly glass: Rect;
  // Whole-pixel centered text origin inside glass.
  readonly textX: number;
}

export interface LaneLayout {
  readonly fontPx: number;
  readonly charWidth: number;
  readonly rowHeight: number;
  readonly laneGap: number;
  readonly padding: number;
  readonly glassTop: number;
  readonly capHeight: number;
  /** glassTop + capHeight: mute hit-test boundary above pattern rows. */
  readonly headerHeight: number;
  readonly capTextY: number;
  readonly scopeTop: number;
  readonly scopeHeight: number;
  /** True when cap inner width fits 5 chars ('MUTED' vs 'M', plus instrument number). */
  readonly roomyCap: boolean;
  readonly playY: number;
  readonly gutter: number;
  readonly detail: Detail;
  readonly lanes: readonly Lane[];
  readonly firstLane: number;
  readonly maxFirstLane: number;
}

function searchFor(zoom: Zoom, channels: number): { readonly from: number; readonly lanes: number } {
  switch (zoom) {
    case 'auto':
      return { from: 0, lanes: Math.min(channels, LANES_WANTED) };
    case 'full':
    case 'noteInstrument':
    case 'note':
      return { from: DETAILS_RICHEST_FIRST.indexOf(zoom), lanes: Math.min(channels, LANES_LEAST) };
    default:
      return unreachable(zoom);
  }
}

/** Lays out channel lanes in CSS px, clamping `firstLane` so no lane is empty. */
export function laneLayout(
  width: number,
  height: number,
  channels: number,
  firstLane: number,
  charWidth: number,
  fontPx: number,
  zoom: Zoom,
  chars: Readonly<Record<Detail, number>>,
): LaneLayout {
  const rowHeight = Math.round(fontPx * ROW_EMS);
  const gutter = Math.round(charWidth * GUTTER_CHARS);
  const laneGap = Math.max(2, Math.round(charWidth * GAP_CHARS));
  const padding = Math.max(2, Math.round(charWidth * PADDING_CHARS));
  const room = Math.max(0, width - gutter);
  // Whole-pixel pitch prevents narrower floor-rounded slots from pushing text into padding.
  const leastPitch = (detail: Detail): number => Math.ceil(chars[detail] * charWidth) + 2 * padding + laneGap;
  const search = searchFor(zoom, channels);
  const detail = DETAILS_RICHEST_FIRST.slice(search.from).find((each) => Math.floor(room / leastPitch(each)) >= search.lanes) ?? 'note';
  const visible = Math.min(channels, Math.max(1, Math.floor(room / leastPitch(detail))));
  const maxFirstLane = Math.max(0, channels - visible);
  const first = Math.max(0, Math.min(Math.round(firstLane), maxFirstLane));
  const pitch = visible > 0 ? room / visible : 0;
  const glassTop = laneGap;
  const textWidth = chars[detail] * charWidth;
  const lanes: Lane[] = [];
  for (let index = 0; index < visible; index++) {
    // Floor running edges so slots tile without overlap, seams, or fractional overflow.
    const left = gutter + Math.floor(index * pitch);
    const right = gutter + Math.floor((index + 1) * pitch);
    const glassX = left + Math.floor(laneGap / 2);
    const glassW = right - left - laneGap;
    lanes.push({
      channel: first + index,
      x: left,
      w: right - left,
      glass: { x: glassX, y: glassTop, w: glassW, h: height - glassTop },
      // Floor preserves padding on both sides.
      textX: glassX + Math.floor((glassW - textWidth) / 2),
    });
  }
  const capHeight = Math.round(rowHeight * (width < PHONE_WIDTH ? CAP_ROWS_PHONE : CAP_ROWS_WIDE));
  const headerHeight = glassTop + capHeight;
  const scopeTop = glassTop + rowHeight;
  return {
    fontPx,
    charWidth,
    rowHeight,
    laneGap,
    padding,
    glassTop,
    capHeight,
    headerHeight,
    capTextY: glassTop + Math.round(rowHeight * 0.55),
    scopeTop,
    scopeHeight: Math.max(0, headerHeight - padding - scopeTop),
    roomyCap: Math.floor(pitch) - laneGap - 2 * padding >= ROOMY_CAP_CHARS * charWidth,
    playY: Math.round(headerHeight + (height - headerHeight) * PLAY_SHARE),
    gutter,
    detail,
    lanes,
    firstLane: first,
    maxFirstLane,
  };
}

/** Next richer ('in') or poorer ('out') detail that changes `layoutAt`; returns 'auto' when it matches auto, or undefined at ends. */
export function zoomStep(direction: 'in' | 'out', detail: Detail, layoutAt: (zoom: Zoom) => LaneLayout): Zoom | undefined {
  const index = DETAILS_RICHEST_FIRST.indexOf(detail);
  const nearestFirst = direction === 'in' ? DETAILS_RICHEST_FIRST.slice(0, index).toReversed() : DETAILS_RICHEST_FIRST.slice(index + 1);
  for (const candidate of nearestFirst) {
    const shown = layoutAt(candidate).detail;
    if (shown !== detail) return shown === layoutAt('auto').detail ? 'auto' : shown;
  }
  return undefined;
}
