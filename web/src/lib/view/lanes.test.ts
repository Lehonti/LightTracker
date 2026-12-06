import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { evenly } from '../../../../test/support/fixtures.ts';
import { COLUMNS, DETAILS_RICHEST_FIRST, type Detail } from './cells.ts';
import { fontPxFor, laneLayout, parseZoom, zoomStep, type LaneLayout, type Zoom } from './lanes.ts';

const ZOOMS = ['auto', 'full', 'noteInstrument', 'note'] as const satisfies readonly Zoom[];

const SEED = 20261114;

// Em widths: VT323 (0.4, measured in Chromium) and DejaVu Sans Mono fallback (1233/2048).
const FACES = { screen: 0.4, fallback: 1233 / 2048 } as const;

const IMPULSE_CHARS = { full: 14, noteInstrument: 6, note: 3 } as const;

function layoutFor(width: number, height: number, channels: number, face: keyof typeof FACES, zoom: Zoom): LaneLayout {
  const fontPx = fontPxFor(width);
  return laneLayout(width, height, channels, 0, FACES[face] * fontPx, fontPx, zoom, COLUMNS.chars);
}

function searchOf(zoom: Zoom, channels: number): { readonly details: readonly Detail[]; readonly wanted: number } {
  if (zoom === 'auto') return { details: DETAILS_RICHEST_FIRST, wanted: Math.min(8, channels) };
  return { details: DETAILS_RICHEST_FIRST.slice(DETAILS_RICHEST_FIRST.indexOf(zoom)), wanted: Math.min(3, channels) };
}

function assertLaws(
  layout: LaneLayout,
  width: number,
  height: number,
  channels: number,
  zoom: Zoom,
  label: string,
  chars: Readonly<Record<Detail, number>> = COLUMNS.chars,
): void {
  const { lanes, laneGap, padding, charWidth, gutter } = layout;
  assert.ok(layout.lanes.length >= Math.min(1, channels) && layout.lanes.length <= channels, `${label}: ${layout.lanes.length} lanes`);
  for (const [index, lane] of lanes.entries()) {
    const where = `${label}: lane ${index}`;
    assert.equal(lane.channel, layout.firstLane + index, `${where}: consecutive channels from the first lane`);
    assert.ok(lane.x >= gutter && lane.x + lane.w <= width, `${where}: slot ${lane.x}+${lane.w} outside ${gutter}..${width}`);
    assert.ok(lane.glass.x >= lane.x && lane.glass.x + lane.glass.w <= lane.x + lane.w, `${where}: glass outside its slot`);
    assert.ok(lane.glass.y >= 0 && Math.abs(lane.glass.y + lane.glass.h - height) < 1e-9, `${where}: glass from ${lane.glass.y} must reach the bottom`);
    assert.ok(lane.textX >= lane.glass.x + padding, `${where}: text starts at ${lane.textX}, glass at ${lane.glass.x}`);
    assert.ok(lane.textX + chars[layout.detail] * charWidth <= lane.glass.x + lane.glass.w - padding, `${where}: text overflows its padding`);
    const next = lanes[index + 1];
    if (next === undefined) continue;
    assert.equal(next.x, lane.x + lane.w, `${where}: slots do not meet`);
    assert.equal(next.glass.x - (lane.glass.x + lane.glass.w), laneGap, `${where}: glass not a gap apart`);
  }
  assert.ok(layout.headerHeight === layout.glassTop + layout.capHeight, `${label}: the cap ends the header`);
  assert.ok(layout.scopeTop > layout.capTextY && layout.scopeTop + layout.scopeHeight <= layout.headerHeight, `${label}: scope outside its cap`);
  assert.ok(layout.playY >= layout.headerHeight && layout.playY <= Math.max(height, layout.headerHeight), `${label}: play band at ${layout.playY}`);
  const { details, wanted } = searchOf(zoom, channels);
  const room = width - gutter;
  const needs = (detail: Detail): number => wanted * (Math.ceil(chars[detail] * charWidth) + 2 * padding + laneGap);
  assert.ok(details.includes(layout.detail), `${label}: ${layout.detail} is richer than ${zoom} asks`);
  if (layout.detail !== 'note') assert.ok(layout.lanes.length >= wanted && needs(layout.detail) <= room, `${label}: ${layout.detail} does not fit ${wanted}`);
  for (const passed of details.slice(0, details.indexOf(layout.detail))) {
    assert.ok(needs(passed) > room, `${label}: ${wanted} lanes would fit at ${passed}, richer than ${layout.detail}`);
  }
}

test('fontPxFor steps cleanly at 600 and 1100 px for every width 0..2000 and fractional boundaries', () => {
  const widths = [...Array.from({ length: 2001 }, (_, width) => width), -1, 599.5, 599.999, 1099.5, 1099.999, 4000];
  for (const width of widths) {
    const want = width < 600 ? 18 : width < 1100 ? 22 : 24;
    assert.equal(fontPxFor(width), want, `fontPxFor(${width})`);
  }
  assert.deepStrictEqual([599, 600, 1099, 1100].map(fontPxFor), [18, 22, 22, 24]);
});

const TABLE = {
  390: { 4: ['noteInstrument', 4], 8: ['note', 8], 16: ['note', 10], 32: ['note', 10] },
  820: { 4: ['full', 4], 8: ['noteInstrument', 8], 16: ['noteInstrument', 12], 32: ['noteInstrument', 12] },
  1080: { 4: ['full', 4], 8: ['full', 8], 16: ['full', 8], 32: ['full', 8] },
  1440: { 4: ['full', 4], 8: ['full', 8], 16: ['full', 10], 32: ['full', 10] },
} as const;
const HEIGHTS = { 390: 520, 820: 900, 1080: 700, 1440: 760 } as const;
const WIDTHS = [390, 820, 1080, 1440] as const;
const CHANNELS = [4, 8, 16, 32] as const;

test('390, 820, 1080 and 1440 px canvases with 4, 8, 16 and 32 channels: the detail and lanes derived by hand', () => {
  for (const width of WIDTHS) {
    for (const channels of CHANNELS) {
      const layout = layoutFor(width, HEIGHTS[width], channels, 'screen', 'auto');
      const [detail, visible] = TABLE[width][channels];
      assert.deepStrictEqual([layout.detail, layout.lanes.length], [detail, visible], `${width} px, ${channels} channels`);
    }
  }
});

test('those canvases keep every law at every zoom, in the screen face and in a wide fallback', () => {
  for (const zoom of ZOOMS) {
    for (const face of ['screen', 'fallback'] as const) {
      for (const width of WIDTHS) {
        for (const channels of CHANNELS) {
          assertLaws(layoutFor(width, HEIGHTS[width], channels, face, zoom), width, HEIGHTS[width], channels, zoom, `${zoom}, ${face} ${width} px, ${channels} channels`);
        }
      }
    }
  }
});

test('a 360 px canvas shows at least 3 lanes of a song of 3 or more channels, at every zoom, in either face', () => {
  for (const zoom of ZOOMS) {
    for (const face of ['screen', 'fallback'] as const) {
      for (let channels = 1; channels <= 32; channels++) {
        const layout = layoutFor(360, 640, channels, face, zoom);
        assert.ok(layout.lanes.length >= Math.min(3, channels), `${zoom}, ${face}, ${channels} channels: ${layout.lanes.length} lanes`);
        assertLaws(layout, 360, 640, channels, zoom, `${zoom}, ${face} 360 px, ${channels} channels`);
      }
    }
  }
});

const FITS = { 390: [3, 6, 10], 820: [6, 12, 20], 1080: [8, 16, 26], 1440: [10, 19, 31] } as const;

test('each detail asked for, at 390, 820, 1080 and 1440 px with 4, 8, 16 and 32 channels: shown as asked, as many lanes as fit', () => {
  for (const width of WIDTHS) {
    for (const channels of CHANNELS) {
      for (const [index, detail] of DETAILS_RICHEST_FIRST.entries()) {
        const layout = layoutFor(width, HEIGHTS[width], channels, 'screen', detail);
        const fit = FITS[width][index] ?? 0;
        assert.deepStrictEqual([layout.detail, layout.lanes.length], [detail, Math.min(channels, fit)], `${detail}, ${width} px, ${channels} channels`);
      }
    }
  }
});

test('a detail asked for gives way where fewer than 3 lanes would fit: full cells in the wide fallback at 390 and 360 px', () => {
  assert.deepStrictEqual([390, 360].map((width) => {
    const layout = layoutFor(width, 640, 32, 'fallback', 'full');
    return [layout.detail, layout.lanes.length];
  }), [['noteInstrument', 4], ['noteInstrument', 3]]);
  const fallback = FACES.fallback * 18;
  assert.equal(Math.floor((390 - Math.round(fallback * 3.4)) / (Math.ceil(13 * fallback) + 15)), 2);
});

test('a kept zoom is read back as itself; any other word is none', () => {
  for (const zoom of ZOOMS) assert.equal(parseZoom(zoom), zoom);
  for (const word of ['', 'Auto', 'AUTO', 'full ', 'notes', 'noteinstrument', 'zoom', '0']) assert.equal(parseZoom(word), undefined, JSON.stringify(word));
});

test('zoomStep moves one detail from the one shown, back to auto where that is what fits, and stops at the ends', () => {
  const desk = (zoom: Zoom): LaneLayout => laneLayout(902, 600, 30, 0, 8.8, 22, zoom, COLUMNS.chars);
  assert.equal(desk('auto').detail, 'noteInstrument');
  assert.equal(zoomStep('out', 'noteInstrument', desk), 'note');
  assert.equal(zoomStep('in', 'noteInstrument', desk), 'full');
  assert.equal(zoomStep('in', 'note', desk), 'auto', 'back to what fits');
  assert.equal(zoomStep('out', 'full', desk), 'auto', 'back to what fits');
  assert.equal(zoomStep('in', 'full', desk), undefined, 'nothing is richer');
  assert.equal(zoomStep('out', 'note', desk), undefined, 'nothing is poorer');
  const phone = (zoom: Zoom): LaneLayout => laneLayout(360, 640, 30, 0, FACES.fallback * 18, 18, zoom, COLUMNS.chars);
  assert.equal(phone('auto').detail, 'note');
  assert.equal(zoomStep('in', 'noteInstrument', phone), undefined, 'full cells would give way');
  assert.equal(zoomStep('in', 'note', phone), 'noteInstrument');
  assert.equal(zoomStep('out', 'noteInstrument', phone), 'auto');
});

test('the cap shrinks on a phone, and a narrow cap says M where a roomy one says MUTED', () => {
  const phone = layoutFor(390, 844, 32, 'screen', 'auto');
  const desk = layoutFor(1440, 844, 32, 'screen', 'auto');
  assert.ok(phone.capHeight / phone.rowHeight < desk.capHeight / desk.rowHeight, `${phone.capHeight} of ${phone.rowHeight}, ${desk.capHeight} of ${desk.rowHeight}`);
  assert.ok(phone.scopeHeight > 0 && desk.scopeHeight > phone.scopeHeight);
  assert.equal(phone.roomyCap, false);
  assert.equal(desk.roomyCap, true);
});

test('a hand-checked layout: 1440 x 760, 32 channels, from the third lane', () => {
  const layout = laneLayout(1440, 760, 32, 2.4, 9.6, 24, 'auto', COLUMNS.chars);
  assert.deepStrictEqual(
    { rowHeight: layout.rowHeight, gutter: layout.gutter, laneGap: layout.laneGap, padding: layout.padding, glassTop: layout.glassTop },
    { rowHeight: 26, gutter: 33, laneGap: 5, padding: 5, glassTop: 5 },
  );
  assert.equal(layout.capHeight, 88);
  assert.equal(layout.headerHeight, 93);
  assert.equal(layout.playY, 293);
  assert.equal(layout.firstLane, 2);
  assert.equal(layout.maxFirstLane, 22);
  assert.deepStrictEqual(layout.lanes[0], { channel: 2, x: 33, w: 140, glass: { x: 35, y: 5, w: 135, h: 755 }, textX: 40 });
  assert.deepStrictEqual(layout.lanes[1], { channel: 3, x: 173, w: 141, glass: { x: 175, y: 5, w: 136, h: 755 }, textX: 180 });
  assert.equal(layout.lanes.at(-1)?.x, 33 + Math.floor(9 * 140.7));
  assert.equal((layout.lanes.at(-1)?.x ?? 0) + (layout.lanes.at(-1)?.w ?? 0), 1440);
});

test("an Impulse Tracker song's 14-character cells take wider lanes: 919 px holds 7 full lanes of 13 characters, 6 of 14 (derived by hand)", () => {
  const at = (chars: Readonly<Record<Detail, number>>): LaneLayout => laneLayout(919, 600, 30, 0, 8.8, 22, 'full', chars);
  assert.equal(at(COLUMNS.chars).lanes.length, 7);
  const impulse = at(IMPULSE_CHARS);
  assert.equal(impulse.lanes.length, 6);
  assert.equal(impulse.detail, 'full');
  assertLaws(impulse, 919, 600, 30, 'full', 'Impulse Tracker at 919 px', IMPULSE_CHARS);
  assert.deepStrictEqual(impulse.lanes[0], { channel: 0, x: 30, w: 148, glass: { x: 32, y: 4, w: 144, h: 596 }, textX: 42 });
});

test(`random canvases keep every law (seed ${SEED})`, () => {
  const seen = { full: 0, noteInstrument: 0, note: 0, someHidden: 0, allShown: 0, clampedBelow: 0, clampedAbove: 0, rounded: 0, phone: 0, gaveWay: 0 };
  const canvases = fc.record(
    {
      width: fc.oneof(fc.integer({ min: 120, max: 3000 }), evenly(120, 3000)),
      height: fc.oneof(fc.integer({ min: 200, max: 2000 }), evenly(200, 2000)),
      channels: fc.integer({ min: 1, max: 64 }),
      chars: fc.constantFrom(COLUMNS.chars, IMPULSE_CHARS),
      firstLane: fc.oneof(fc.integer({ min: -4, max: 40 }), evenly(-4, 40)),
      em: evenly(0.38, 0.66),
      zoom: fc.constantFrom(...ZOOMS),
    },
    { noNullPrototype: true },
  );
  fc.assert(
    fc.property(canvases, ({ width, height, channels, chars, firstLane, em, zoom }) => {
      const fontPx = fontPxFor(width);
      const layout = laneLayout(width, height, channels, firstLane, em * fontPx, fontPx, zoom, chars);
      const label = JSON.stringify({ width, height, channels, chars, firstLane, em, zoom });
      // Laws require room for at least one note lane; narrower canvases still get 1 lane.
      if (width - layout.gutter >= chars.note * layout.charWidth + 2 * layout.padding + layout.laneGap) assertLaws(layout, width, height, channels, zoom, label, chars);
      else assert.equal(layout.lanes.length, 1, label);
      if (zoom !== 'auto' && layout.detail !== zoom) seen.gaveWay++;
      assert.ok(layout.firstLane >= 0 && layout.firstLane <= layout.maxFirstLane && layout.firstLane + layout.lanes.length <= channels, label);
      seen[layout.detail]++;
      if (layout.lanes.length < channels) seen.someHidden++;
      else seen.allShown++;
      if (firstLane < 0 && layout.firstLane === 0) seen.clampedBelow++;
      if (Math.round(firstLane) > layout.maxFirstLane) seen.clampedAbove++;
      if (!Number.isInteger(firstLane) && layout.firstLane > 0 && layout.firstLane < layout.maxFirstLane) seen.rounded++;
      if (width < 600) seen.phone++;
    }),
    { seed: SEED, numRuns: 4000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 50, `only ${count} layouts: ${kind}`);
});
