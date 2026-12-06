import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { specialFixtureBytes } from '../../../test/support/corpus.ts';
import { getShippedHost } from '../../../test/support/wasm-host.ts';
import type { ChannelView, EngineView } from '../lib/engine/protocol.ts';
import { parseColor, type Color } from '../lib/view/color.ts';
import type { LaneLayout, Zoom } from '../lib/view/lanes.ts';
import { Painter, type FontMetrics, type Palette } from './draw.ts';

interface Drawn {
  readonly texts: { readonly text: string; readonly x: number; readonly style: string }[];
  readonly strokes: string[];
  readonly rects: { readonly x: number; readonly y: number; readonly w: number; readonly h: number }[];
}

function recordingContext(drawn: Drawn): CanvasRenderingContext2D {
  const state: Record<string | symbol, unknown> = {};
  const calls: Record<string, (...args: readonly unknown[]) => unknown> = {
    fillText: (text, x) => drawn.texts.push({ text: String(text), x: Number(x), style: String(state['fillStyle']) }),
    stroke: () => drawn.strokes.push(String(state['strokeStyle'])),
    fillRect: (x, y, w, h) => drawn.rects.push({ x: Number(x), y: Number(y), w: Number(w), h: Number(h) }),
    createLinearGradient: () => ({ addColorStop: () => undefined }),
  };
  const context = new Proxy(state, {
    get: (target, key) => (typeof key === 'string' && key in calls ? calls[key] : key in target ? target[key] : () => undefined),
    set: (target, key, value) => {
      target[key] = value;
      return true;
    },
  });
  return context as unknown as CanvasRenderingContext2D; // the painter calls only what the Proxy answers
}

const color = (red: number, green: number, blue: number): Color => ({ red, green, blue, alpha: 1 });
const PALETTE: Palette = {
  ground: color(10, 10, 10),
  glass: color(20, 20, 20),
  glassEdge: color(30, 30, 30),
  ink: color(240, 240, 240),
  inkDim: color(160, 160, 160),
  inkMuted: color(120, 120, 120),
  inkFaint: color(90, 90, 90),
  now: color(250, 180, 40),
  nowSoft: color(80, 60, 20),
  light: false,
};
const METRICS: FontMetrics = { family: 'monospace', fontPx: 16, charWidth: 8 };

function silent(channels: number): EngineView {
  const voice: ChannelView = { active: false, instrument: undefined, sampleIndex: undefined, position: 0, step: 0, level: 0, pan: 128, note: undefined, triggeredAt: undefined };
  return { order: 0, pattern: 0, row: 0, rows: 64, tick: 0, speed: 6, tempo: 125, globalVolume: 64, frames: 0, seconds: 0, ended: false, loopCount: 0, channels: Array.from({ length: channels }, () => voice) };
}

interface Canvas {
  readonly painter: Painter;
  readonly drawn: Drawn;
}

function canvas(): Canvas {
  const drawn: Drawn = { texts: [], strokes: [], rects: [] };
  return { painter: new Painter(recordingContext(drawn)), drawn };
}

function paintSong(bytes: Uint8Array, width: number, zoom: Zoom, muted: readonly number[], on: Canvas = canvas()): { readonly drawn: Drawn; readonly layout: LaneLayout } {
  const opened = getShippedHost().openSong(bytes);
  if (!opened.ok) return assert.fail(`refused: ${JSON.stringify(opened.error)}`);
  try {
    const { module } = opened.value.facts();
    const { drawn } = on;
    drawn.texts.length = 0;
    drawn.strokes.length = 0;
    drawn.rects.length = 0;
    const frame: Parameters<Painter['paint']>[2] = {
      module,
      words: opened.value.words(),
      view: silent(module.channels),
      muted,
      solo: undefined,
      firstLane: 0,
      zoom,
      loops: false,
      song: { first: 0, restart: 0 },
      row: 0,
      now: 0,
      sounding: false,
    };
    const layout = on.painter.paint(width, 600, frame, PALETTE, METRICS);
    return { drawn, layout };
  } finally {
    opened.value.free();
  }
}

test('every lane of a 64-channel song keeps its muting, the 40th as the first: its edge and its cap say MUTED', () => {
  const wide = specialFixtureBytes('draw-64ch.it');
  const heard = paintSong(wide, 3000, 'note', []);
  const silenced = paintSong(wide, 3000, 'note', [39]);
  assert.equal(silenced.layout.lanes.length, 64, 'premise: every channel has a lane');
  assert.equal(heard.drawn.strokes.length, 64, 'premise: one edge for each lane, and no scope while nothing sounds');
  const differ = silenced.drawn.strokes.flatMap((style, lane) => (style === heard.drawn.strokes[lane] ? [] : [lane]));
  assert.deepStrictEqual(differ, [39], 'only the 40th lane wears the muted edge');
  const lane = silenced.layout.lanes[39] ?? assert.fail('no 40th lane');
  const words = silenced.drawn.texts.filter(({ text }) => text === 'MUTED' || text === 'M');
  assert.equal(words.length, 1, 'one lane says it is muted');
  const [word] = words;
  assert.ok(word !== undefined && word.x >= lane.glass.x && word.x < lane.glass.x + lane.glass.w, `the word sits in lane 40: ${JSON.stringify(word)}`);
});

test("an Impulse Tracker lane draws C-5 01 v64 A06, and the dots of a lone note's empty groups 5, 8.5 and 12.5 characters in", () => {
  const song = specialFixtureBytes('cells-impulse.it');
  const { drawn, layout } = paintSong(song, 1200, 'full', []);
  assert.equal(layout.detail, 'full');
  assert.ok(drawn.texts.some(({ text }) => text === 'C-5 01 v64 A06'), 'the whole cell, its volume column three wide');
  const lane = layout.lanes[0] ?? assert.fail('no lane');
  const dots = new Set(drawn.rects.filter(({ w, h, x }) => w === 2 && h === 2 && x >= lane.glass.x && x < lane.glass.x + lane.glass.w).map(({ x }) => x - lane.textX));
  assert.deepStrictEqual([...dots].sort((a, b) => a - b), [39, 67, 99]);
});

test('a painter that drew a 4-channel song first mutes the 40th lane of a 64-channel song: its lanes grow with the song', () => {
  const narrow = specialFixtureBytes('draw-narrow.it');
  const on = canvas();
  assert.equal(paintSong(narrow, 3000, 'note', [], on).layout.lanes.length, 4, 'premise: four lanes first');
  const { drawn, layout } = paintSong(specialFixtureBytes('draw-64ch.it'), 3000, 'note', [39], on);
  assert.equal(layout.lanes.length, 64);
  assert.equal(drawn.texts.filter(({ text }) => text === 'MUTED' || text === 'M').length, 1, 'the 40th lane says it is muted');
});

test("an Impulse Tracker song lays out at another zoom with its own 14-character cells, as it paints", () => {
  const song = specialFixtureBytes('draw-30ch.it');
  const on = canvas();
  const painted = paintSong(song, 1200, 'full', [], on).layout;
  assert.deepStrictEqual(on.painter.layoutAt('full'), painted);
});

function linearChannel(channel: number): number {
  const s = channel / 255;
  return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
}

function luminance(c: Color): number {
  return 0.2126 * linearChannel(c.red) + 0.7152 * linearChannel(c.green) + 0.0722 * linearChannel(c.blue);
}

function compositeOver(fg: Color, bg: Color): Color {
  return {
    red: fg.red * fg.alpha + bg.red * (1 - fg.alpha),
    green: fg.green * fg.alpha + bg.green * (1 - fg.alpha),
    blue: fg.blue * fg.alpha + bg.blue * (1 - fg.alpha),
    alpha: 1,
  };
}

function contrastRatio(fg: Color, bg: Color): number {
  const la = luminance(compositeOver(fg, bg));
  const lb = luminance(bg);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function readThemeTokens(css: string, light: boolean): ReadonlyMap<string, Color> {
  const split = css.indexOf('@media (prefers-color-scheme: light)');
  assert.ok(split > 0, 'global.css defines dark and light token blocks');
  const section = light ? css.slice(split) : css.slice(0, split);
  const block = section.match(/:root\s*\{([\s\S]*?)\}/);
  assert.ok(block?.[1] !== undefined, `${light ? 'light' : 'dark'} :root block exists`);
  const tokens = new Map<string, Color>();
  for (const match of block[1].matchAll(/(--[a-z0-9-]+):\s*([^;]+);/g)) {
    const [, name, value] = match;
    if (name === undefined || value === undefined) continue;
    const parsed = parseColor(value);
    if (parsed.ok) tokens.set(name, parsed.value);
  }
  return tokens;
}

test('both themes meet WCAG contrast for control borders and painted canvas text', () => {
  const css = readFileSync(new URL('../styles/global.css', import.meta.url), 'utf8');
  const song = specialFixtureBytes('draw-contrast.it');
  const opened = getShippedHost().openSong(song);
  if (!opened.ok) return assert.fail(`refused: ${JSON.stringify(opened.error)}`);
  try {
    const { module } = opened.value.facts();
    const words = opened.value.words();
    for (const light of [false, true]) {
      const theme = light ? 'light' : 'dark';
      const tokens = readThemeTokens(css, light);
      const token = (name: string): Color => tokens.get(name) ?? assert.fail(`${theme} lacks ${name}`);
      const track = token('--track');
      for (const surface of ['--space-0', '--space-1', '--space-2', '--space-3']) {
        const ratio = contrastRatio(track, token(surface));
        assert.ok(ratio >= 3.0, `${theme} --track on ${surface} contrast ${ratio.toFixed(2)} < 3.0`);
      }
      const themePalette: Palette = {
        ground: token('--space-1'),
        glass: token('--space-2'),
        glassEdge: token('--line'),
        ink: token('--ink'),
        inkDim: token('--ink-2'),
        inkMuted: token('--ink-3'),
        inkFaint: token('--line-strong'),
        now: token('--now'),
        nowSoft: token('--now-soft'),
        light,
      };
      const on = canvas();
      const layout = on.painter.paint(
        800,
        600,
        {
          module,
          words,
          view: { ...silent(module.channels), row: 2 },
          muted: [1],
          solo: undefined,
          firstLane: 0,
          zoom: 'note',
          loops: false,
          song: { first: 0, restart: 0 },
          row: 2,
          now: 0,
          sounding: false,
        },
        themePalette,
        METRICS,
      );
      const lane0 = layout.lanes[0] ?? assert.fail('no lane 0');
      const mutedCap = on.drawn.texts.find(({ text }) => text === '02');
      assert.ok(mutedCap !== undefined, `${theme}: muted channel cap 02 was painted`);
      const parsedMutedCap = parseColor(mutedCap.style);
      assert.ok(parsedMutedCap.ok, `${theme}: muted cap style parsed`);
      const mutedCapRatio = contrastRatio(parsedMutedCap.value, themePalette.glass);
      assert.ok(mutedCapRatio >= 4.5, `${theme}: muted channel number contrast ${mutedCapRatio.toFixed(2)} < 4.5`);
      for (const item of on.drawn.texts) {
        const parsed = parseColor(item.style);
        assert.ok(parsed.ok, `${theme}: painted text style parsed (${item.style})`);
        const bg = item.x < lane0.glass.x ? themePalette.ground : themePalette.glass;
        const ratio = contrastRatio(parsed.value, bg);
        assert.ok(ratio >= 3.0, `${theme}: canvas text "${item.text}" (${item.style}) contrast ${ratio.toFixed(2)} < 3.0`);
      }
    }
  } finally {
    opened.value.free();
  }
});
