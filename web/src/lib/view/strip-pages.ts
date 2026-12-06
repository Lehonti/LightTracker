/** Button left/right edges in px from scrolled content start. */
export interface Span {
  readonly left: number;
  readonly right: number;
}

export interface RowView {
  readonly scroll: number;
  readonly width: number;
  readonly padStart: number;
  readonly padEnd: number;
  readonly maxScroll: number;
}

// Subpixel layout tolerance (px).
const SLACK = 0.5;

function edges(view: RowView): { readonly start: number; readonly end: number } {
  return { start: view.scroll + view.padStart - SLACK, end: view.scroll + view.width - view.padEnd + SLACK };
}

/** First and last button indices wholly in view, or undefined if none. */
export function wholeInView(spans: readonly Span[], view: RowView): { readonly first: number; readonly last: number } | undefined {
  const { start, end } = edges(view);
  const first = spans.findIndex((span) => span.left >= start && span.right <= end);
  if (first < 0) return undefined;
  let last = first;
  while ((spans[last + 1]?.right ?? Number.POSITIVE_INFINITY) <= end) last++;
  return { first, last };
}

/** True when already scrolled to start (`-1`) or end (`1`). */
export function atEnd(view: RowView, step: -1 | 1): boolean {
  return step < 0 ? view.scroll <= SLACK : view.scroll >= view.maxScroll - SLACK;
}

function firstAt(spans: readonly Span[], view: RowView, index: number): number {
  const left = spans[index]?.left ?? 0;
  return Math.min(view.maxScroll, Math.max(0, left - view.padStart));
}

/** Next (`1`) or previous (`-1`) page scroll offset snapped to a whole leading button, or current scroll at ends. */
export function pageScroll(spans: readonly Span[], view: RowView, step: -1 | 1): number {
  if (spans.length === 0 || atEnd(view, step)) return view.scroll;
  const { start, end } = edges(view);
  if (step > 0) {
    const next = spans.findIndex((span) => span.right > end);
    if (next < 0) return view.maxScroll;
    const target = firstAt(spans, view, next);
    // Button wider than viewport: advance to the next button so paging never stalls.
    return target > view.scroll + SLACK ? target : next + 1 < spans.length ? firstAt(spans, view, next + 1) : view.maxScroll;
  }
  const before = spans.findLastIndex((span) => span.left < start);
  if (before < 0) return 0;
  // Align `before`'s right edge with view end, then snap to first whole button.
  const ending = (spans[before]?.right ?? 0) + view.padEnd - view.width;
  const first = spans.findIndex((span) => span.left - view.padStart >= ending - SLACK);
  const target = first < 0 ? 0 : firstAt(spans, view, first);
  return target < view.scroll - SLACK ? target : firstAt(spans, view, before);
}

/** Nearest scroll offset that shows `span` whole. */
export function revealScroll(span: Span, view: RowView): number {
  const showsStart = span.left - view.padStart;
  const showsEnd = span.right + view.padEnd - view.width;
  const target = view.scroll > showsStart ? showsStart : view.scroll < showsEnd ? showsEnd : view.scroll;
  return Math.min(view.maxScroll, Math.max(0, target));
}
