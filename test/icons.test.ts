import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { DRAWINGS, PNG_ICONS } from '../web/src/lib/icons.ts';
import { pngSize } from './support/png.ts';

const ROOT = new URL('../', import.meta.url);
const read = (path: string): string => readFileSync(new URL(path, ROOT), 'utf8');

const DRAWN = {
  tile: read(DRAWINGS.tile),
  fullBleed: read(DRAWINGS.fullBleed),
  monochrome: read(DRAWINGS.monochrome),
  favicon: read('web/public/favicon.svg'),
  mark: read('web/src/icons/mark.svg'),
} as const;

function centerOf(svg: string): readonly [number, number] {
  const box = /viewBox="0 0 ([\d.]+) ([\d.]+)"/.exec(svg);
  if (box === null) throw new Error('a drawing without a viewBox from the origin');
  return [Number(box[1]) / 2, Number(box[2]) / 2];
}

function waveOf(svg: string): readonly (readonly [number, number])[] {
  const paths = svg.match(/<path\b[^>]*>/g) ?? [];
  const wave = paths.find((path) => path.includes('id="wave"')) ?? (paths.length === 1 ? paths[0] : undefined);
  const data = wave === undefined ? null : /\bd="M([\d. ]+)"/.exec(wave);
  if (data?.[1] === undefined) throw new Error('a drawing without a wave written as one absolute polyline');
  const numbers = data[1].trim().split(/\s+/).map(Number);
  return Array.from({ length: numbers.length / 2 }, (_, index) => [numbers[2 * index] ?? NaN, numbers[2 * index + 1] ?? NaN] as const);
}

test('every drawing draws one wave: five strokes, up first, centered, at one slope', () => {
  const slopes = Object.entries(DRAWN).map(([name, svg]) => {
    const [cx, cy] = centerOf(svg);
    const points = waveOf(svg);
    assert.equal(points.length, 6, `${name}: five strokes join six points`);
    const step = (points[1]?.[0] ?? NaN) - (points[0]?.[0] ?? NaN);
    const amplitude = (points[0]?.[1] ?? NaN) - cy;
    assert.ok(step > 0 && amplitude > 0, `${name}: it runs left to right, and starts below the middle (+y is down)`);
    points.forEach(([x, y], index) => {
      assert.ok(Math.abs(x - (cx + (index - 2.5) * step)) < 1e-9, `${name}: point ${index} is centered and evenly stepped`);
      assert.ok(Math.abs(y - (index % 2 === 0 ? cy + amplitude : cy - amplitude)) < 1e-9, `${name}: point ${index} alternates`);
    });
    return amplitude / step;
  });
  for (const slope of slopes) assert.ok(Math.abs(slope - (slopes[0] ?? NaN)) < 1e-9, `one slope in every drawing: ${slopes.join(', ')}`);
});

test('the full-bleed tile carries exactly the art of the rounded one', () => {
  const art = (svg: string): string => svg.slice(svg.indexOf('<g id="art">'), svg.lastIndexOf('</g>') + '</g>'.length);
  assert.ok(art(DRAWN.tile).startsWith('<g id="art">'), 'the tile groups its art');
  assert.equal(art(DRAWN.fullBleed), art(DRAWN.tile));
  assert.match(DRAWN.tile, /<rect id="tile" width="512" height="512" rx="112"/, 'the tile is rounded');
  assert.match(DRAWN.fullBleed, /<rect id="tile" width="512" height="512" fill=/, 'its twin is not');
});

test('the monochrome drawing carries the silhouette in white on a transparent ground, with no tile', () => {
  assert.doesNotMatch(DRAWN.monochrome, /<rect id="tile"/, 'a monochrome icon has no tile');
  assert.ok(DRAWN.monochrome.includes('<g id="art">'), 'the monochrome drawing groups its art');
  assert.deepEqual([...new Set(DRAWN.monochrome.match(/#[0-9a-fA-F]{3,8}\b/g))], ['#ffffff'], 'only white color tokens');
});

test('the bare mark is the wave alone, on the 32-unit grid, in the color of the text around it', () => {
  assert.match(DRAWN.mark, /viewBox="0 0 32 32"/);
  assert.deepEqual(DRAWN.mark.match(/<(?!svg|\/svg)\w+/g), ['<path'], 'one path and nothing else: no tile');
  assert.match(DRAWN.mark, /stroke="currentColor"/);
  assert.match(DRAWN.mark, /fill="none"/);
  assert.match(DRAWN.favicon, /viewBox="0 0 32 32"/);
});

test('every committed PNG is a PNG of the size its table declares', () => {
  for (const icon of PNG_ICONS) {
    assert.deepEqual(pngSize(readFileSync(new URL(`web/public/${icon.file}`, ROOT))), { width: icon.size, height: icon.size }, icon.file);
  }
});
