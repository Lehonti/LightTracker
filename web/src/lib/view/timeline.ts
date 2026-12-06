import type { EngineView } from '../engine/protocol.ts';
import { firstOrderOf, nextOrder, patternAt, rowsOf, TICK_SECONDS_AT_ONE_BPM, totalOrders, type Module, type SongTimeline } from '../module.ts';

interface RowAt {
  readonly order: number;
  readonly row: number;
  readonly pattern: number;
  readonly rows: number;
}

/** Mutable row cursor updated in place by `seekRow` (zero-allocation). */
export type RowCursor = { -readonly [Key in keyof RowAt]: RowAt[Key] };

export interface SongSpan {
  /** First order; backward walk stops before it (except subsong 0, which wraps when looping). */
  readonly first: number;
  /** Target order when leaving the order list while looping. */
  readonly restart: number;
}

export function firstSong(module: Module): SongSpan {
  return { first: 0, restart: module.restartOrder };
}

export function songSpanOf(module: Module, timeline: SongTimeline, subsong: number): SongSpan {
  if (subsong === 0) return firstSong(module);
  const first = firstOrderOf(timeline);
  return { first, restart: first };
}

// Cap below 1 so the next row begins only when its engine report arrives.
const LAST_FRACTION = 0.999;

function hasEmptyPattern(module: Module): boolean {
  for (let index = 0; index < module.patterns.length; index++) if ((module.patterns[index]?.rows ?? 1) < 1) return true;
  return false;
}

/**
 * Row at `offset` rows from `(order, row)` in `song`. Follows sequential order list only (no jump/break/loop effects);
 * returns undefined when leaving bounds without `loops` or if any pattern has 0 rows.
 */
export function offsetRow(
  module: Module,
  order: number,
  row: number,
  offset: number,
  loops: boolean,
  song: SongSpan = firstSong(module),
): RowAt | undefined {
  const at: RowCursor = { order: 0, row: 0, pattern: 0, rows: 0 };
  return seekRow(module, order, row, offset, loops, at, song) ? at : undefined;
}

/** Moves `cursor` like `offsetRow` in place (zero-allocation); leaves `cursor` unchanged on false. */
export function seekRow(module: Module, order: number, row: number, offset: number, loops: boolean, cursor: RowCursor, song: SongSpan): boolean {
  if (hasEmptyPattern(module)) return false;
  const end = totalOrders(module);
  let atOrder = order;
  let atRow = row + offset;
  while (atRow >= rowsOf(module, atOrder)) {
    atRow -= rowsOf(module, atOrder);
    const next = nextOrder(module, atOrder);
    const leaves = next >= end;
    if (leaves && !loops) return false;
    atOrder = leaves ? song.restart : next;
  }
  while (atRow < 0) {
    atOrder--;
    if (atOrder < song.first) {
      if (!loops || song.first > 0) return false;
      atOrder = module.orders.length - 1;
    }
    atRow += rowsOf(module, atOrder);
  }
  cursor.order = atOrder;
  cursor.row = atRow;
  cursor.pattern = patternAt(module, atOrder) ?? 0;
  cursor.rows = rowsOf(module, atOrder);
  return true;
}

/** Fractional row in `[row, row + 1)` at `elapsedMs` past `view`; advances at most 1 tick while playing and clamps at 0.999 under pattern delay (`EEx`). */
export function smoothRow(view: EngineView, elapsedMs: number, playing: boolean): number {
  if (!playing) return view.row + Math.min(view.tick / Math.max(view.speed, 1), LAST_FRACTION);
  const tickMs = (TICK_SECONDS_AT_ONE_BPM * 1000) / Math.max(view.tempo, 1);
  const ticks = view.tick + Math.min(Math.max(elapsedMs, 0) / tickMs, 1);
  return view.row + Math.min(ticks / Math.max(view.speed, 1), LAST_FRACTION);
}
