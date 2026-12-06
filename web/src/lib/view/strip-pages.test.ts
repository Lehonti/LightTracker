import assert from 'node:assert/strict';
import { test } from 'node:test';
import { atEnd, pageScroll, revealScroll, type RowView, type Span, wholeInView } from './strip-pages.ts';

const PAD = 4;
const GAP = 4;

function spansOf(widths: readonly number[]): readonly Span[] {
  let left = PAD;
  return widths.map((width) => {
    const span = { left, right: left + width };
    left += width + GAP;
    return span;
  });
}

function viewOf(spans: readonly Span[], width: number, scroll: number): RowView {
  const content = (spans.at(-1)?.right ?? 0) + PAD;
  return { scroll, width, padStart: PAD, padEnd: PAD, maxScroll: Math.max(0, content - width) };
}

test('a page on brings the first button past the view first; a page back returns', () => {
  const spans = spansOf(Array.from({ length: 40 }, () => 32));
  const start = viewOf(spans, 400, 0);
  assert.deepEqual(wholeInView(spans, start), { first: 0, last: 10 }, 'eleven buttons of 36 px fit 392 px');
  const next = pageScroll(spans, start, 1);
  assert.equal(next, (spans[11]?.left ?? 0) - PAD, 'button 11 comes first');
  assert.deepEqual(wholeInView(spans, viewOf(spans, 400, next)), { first: 11, last: 21 });
  assert.equal(pageScroll(spans, viewOf(spans, 400, next), -1), 0, 'a page back ends with button 10: the start again');
});

test('a button cut at either edge is the one the page brings whole', () => {
  const spans = spansOf(Array.from({ length: 40 }, () => 32));
  const cut = viewOf(spans, 400, 20);
  assert.deepEqual(wholeInView(spans, cut), { first: 1, last: 10 });
  assert.equal(pageScroll(spans, cut, -1), 0, 'back: the cut first button whole again');
  assert.equal(pageScroll(spans, cut, 1), (spans[11]?.left ?? 0) - PAD, 'on: button 11, cut at the end, comes first');
});

test('the ends: a page on stops at the furthest offset, and neither end goes further', () => {
  const spans = spansOf(Array.from({ length: 40 }, () => 32));
  const last = viewOf(spans, 400, 0).maxScroll;
  assert.equal(pageScroll(spans, viewOf(spans, 400, last - 100), 1), last, 'the last page is held to the row');
  assert.equal(atEnd(viewOf(spans, 400, last), 1), true);
  assert.equal(pageScroll(spans, viewOf(spans, 400, last), 1), last, 'at the end a page on is no move');
  assert.equal(atEnd(viewOf(spans, 400, 0), -1), true);
  assert.equal(pageScroll(spans, viewOf(spans, 400, 0), -1), 0, 'at the start a page back is no move');
  const few = spansOf([32, 32, 32]);
  const fits = viewOf(few, 400, 0);
  assert.deepEqual([atEnd(fits, -1), atEnd(fits, 1), pageScroll(few, fits, 1)], [true, true, 0], 'a row that fits pages nowhere');
  assert.equal(pageScroll([], viewOf([], 400, 0), 1), 0, 'an empty row');
});

test('a button wider than the view: a page on still moves', () => {
  const spans = spansOf([500, 32, 32]);
  const view = viewOf(spans, 400, 0);
  assert.equal(wholeInView(spans, view), undefined, 'no button stands wholly in view');
  const moved = pageScroll(spans, view, 1);
  assert.equal(moved, view.maxScroll, 'the button after the wide one would come first: the row ends sooner');
  assert.deepEqual(wholeInView(spans, viewOf(spans, 400, moved)), { first: 1, last: 2 });
});

test('a button the keys focus is shown whole with the least scroll, and one in view stays put', () => {
  const spans = spansOf(Array.from({ length: 40 }, () => 32));
  const view = viewOf(spans, 400, 20);
  const [cutAtStart, inView, cutAtEnd, far] = [spans[0], spans[5], spans[11], spans[30]];
  assert.ok(cutAtStart !== undefined && inView !== undefined && cutAtEnd !== undefined && far !== undefined);
  assert.equal(revealScroll(cutAtStart, view), 0, 'cut at the start: back to its left edge');
  assert.equal(revealScroll(inView, view), 20, 'wholly in view: no scroll');
  assert.equal(revealScroll(cutAtEnd, view), cutAtEnd.right + PAD - 400, 'cut at the end: on until its right edge shows');
  const shown = viewOf(spans, 400, revealScroll(far, view));
  const whole = wholeInView(spans, shown);
  assert.ok(whole !== undefined && whole.last === 30, `a far button ends the view (${JSON.stringify(whole)})`);
});

// Deterministic xorshift32 in [0, 1); Weyl-multiply seed to avoid low-seed bias.
function numbers(seed: number): () => number {
  let state = Math.imul(seed, 0x9e3779b9) >>> 0 || 1;
  return () => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    state >>>= 0;
    return state / 2 ** 32;
  };
}

test('paging from either end shows every button wholly on some page, moving each press, across varied rows', () => {
  let paged = 0;
  for (let seed = 1; seed <= 200; seed++) {
    const next = numbers(seed);
    const widths = Array.from({ length: 1 + Math.floor(next() * 90) }, () => 26 + Math.floor(next() * 30));
    const width = 120 + Math.floor(next() * 600);
    const spans = spansOf(widths);
    for (const step of [1, -1] as const) {
      let scroll = step > 0 ? 0 : viewOf(spans, width, 0).maxScroll;
      const seen = new Set<number>();
      for (let press = 0; press <= spans.length; press++) {
        const view = viewOf(spans, width, scroll);
        const whole = wholeInView(spans, view);
        for (let index = whole?.first ?? 0; whole !== undefined && index <= whole.last; index++) seen.add(index);
        if (atEnd(view, step)) break;
        const moved = pageScroll(spans, view, step);
        paged++;
        assert.ok(step > 0 ? moved > scroll : moved < scroll, `seed ${seed} step ${step}: a press at ${scroll} moves the row (to ${moved})`);
        assert.ok(moved >= 0 && moved <= view.maxScroll, `seed ${seed}: ${moved} within the row`);
        const after = wholeInView(spans, viewOf(spans, width, moved));
        const firstLeft = after === undefined ? undefined : spans[after.first]?.left;
        assert.ok(moved === 0 || moved === view.maxScroll || firstLeft === moved + PAD, `seed ${seed} step ${step}: a whole button starts the page at ${moved} (${JSON.stringify(after)})`);
        const cut = spans.findLastIndex((span) => span.left < scroll + PAD - 0.5);
        if (step < 0 && cut >= 0 && after !== undefined) assert.ok(cut >= after.first && cut <= after.last, `seed ${seed}: button ${cut}, cut at ${scroll}, is whole after a page back (${JSON.stringify(after)})`);
        scroll = moved;
      }
      assert.ok(atEnd(viewOf(spans, width, scroll), step), `seed ${seed} step ${step}: the presses reach the far end`);
      assert.equal(seen.size, spans.length, `seed ${seed} step ${step}: every button stood wholly in view (${seen.size} of ${spans.length})`);
    }
  }
  assert.ok(paged > 1000, `premise: the rows took many pages (${paged})`);
});
