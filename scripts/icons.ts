import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium, type Page } from 'playwright';
import { DRAWINGS, PNG_ICONS, type Drawing } from '../web/src/lib/icons.ts';
import { unreachable } from '../web/src/lib/result.ts';
import { pngSize } from '../test/support/png.ts';

const ROOT = fileURLToPath(new URL('../', import.meta.url));

const SAFE_RADIUS = 0.4;

interface Inspection {
  readonly minAlpha: number;
  readonly cornerAlpha: number;
  readonly centerAlpha: number;
  readonly outsideDifference: number;
}

const dataUrl = (type: string, bytes: Uint8Array): string => `data:${type};base64,${Buffer.from(bytes).toString('base64')}`;

async function render(page: Page, svg: string, size: number): Promise<Buffer> {
  await page.setViewportSize({ width: size, height: size });
  await page.setContent('<!doctype html><style>html,body{margin:0;background:transparent}img{display:block}</style><img alt="">');
  await page.locator('img').evaluate(async (image, [source, side]) => {
    if (!(image instanceof HTMLImageElement)) throw new Error('the render page lost its image');
    image.width = side;
    image.height = side;
    image.src = source;
    await image.decode();
  }, [dataUrl('image/svg+xml', Buffer.from(svg)), size] as const);
  return page.screenshot({ omitBackground: true, clip: { x: 0, y: 0, width: size, height: size } });
}

function withoutArt(page: Page, svg: string): Promise<string> {
  return page.evaluate((source) => {
    const drawing = new DOMParser().parseFromString(source, 'image/svg+xml');
    const art = drawing.getElementById('art');
    if (art === null) throw new Error('the drawing has no #art group');
    art.remove();
    return new XMLSerializer().serializeToString(drawing);
  }, svg);
}

function inspect(page: Page, png: Buffer, artless: Buffer): Promise<Inspection> {
  return page.evaluate(async ([image, ground, safeRadius]) => {
    async function pixels(source: string): Promise<ImageData> {
      const decoded = new Image();
      decoded.src = source;
      await decoded.decode();
      const canvas = document.createElement('canvas');
      canvas.width = decoded.naturalWidth;
      canvas.height = decoded.naturalHeight;
      const context = canvas.getContext('2d');
      if (context === null) throw new Error('the render page cannot draw on a canvas');
      context.drawImage(decoded, 0, 0);
      return context.getImageData(0, 0, canvas.width, canvas.height);
    }
    const [drawn, tile] = await Promise.all([pixels(image), pixels(ground)]);
    const size = drawn.width;
    const alpha = (x: number, y: number): number => drawn.data[(y * size + x) * 4 + 3] ?? -1;
    let minAlpha = 255;
    let outsideDifference = 0;
    const center = size / 2;
    const radius = safeRadius * size;
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        const at = (y * size + x) * 4;
        minAlpha = Math.min(minAlpha, drawn.data[at + 3] ?? -1);
        if ((x + 0.5 - center) ** 2 + (y + 0.5 - center) ** 2 <= radius ** 2) continue;
        for (let channel = 0; channel < 4; channel++) {
          outsideDifference = Math.max(outsideDifference, Math.abs((drawn.data[at + channel] ?? -1) - (tile.data[at + channel] ?? -1)));
        }
      }
    }
    return { minAlpha, cornerAlpha: alpha(0, 0), centerAlpha: alpha(size / 2, size / 2), outsideDifference };
  }, [dataUrl('image/png', png), dataUrl('image/png', artless), SAFE_RADIUS] as const);
}

function judge(drawing: Drawing, file: string, inspection: Inspection): void {
  switch (drawing) {
    case 'tile':
      assert.equal(inspection.cornerAlpha, 0, `${file}: the rounded tile leaves its corners transparent`);
      assert.equal(inspection.centerAlpha, 255, `${file}: the tile is opaque inside`);
      break;
    case 'fullBleed':
      assert.equal(inspection.minAlpha, 255, `${file}: a full-bleed render is opaque to its edges`);
      // Allow <=1/255 blur tail outside the maskable safe circle.
      assert.ok(inspection.outsideDifference <= 1, `${file}: art reaches outside the safe circle (a channel differs by ${inspection.outsideDifference})`);
      break;
    case 'monochrome':
      assert.equal(inspection.cornerAlpha, 0, `${file}: a monochrome icon has a transparent ground`);
      assert.equal(inspection.centerAlpha, 255, `${file}: the wave is opaque at the center`);
      assert.ok(inspection.outsideDifference <= 1, `${file}: art reaches outside the safe circle (a channel differs by ${inspection.outsideDifference})`);
      break;
    default:
      unreachable(drawing);
  }
}

const browser = await chromium.launch();
try {
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  for (const icon of PNG_ICONS) {
    const svg = await readFile(`${ROOT}${DRAWINGS[icon.drawing]}`, 'utf8');
    const png = await render(page, svg, icon.size);
    const artless = await render(page, await withoutArt(page, svg), icon.size);
    const inspection = await inspect(page, png, artless);
    judge(icon.drawing, icon.file, inspection);
    assert.deepEqual(pngSize(png), { width: icon.size, height: icon.size }, `${icon.file}: the size the table declares`);
    await writeFile(`${ROOT}web/public/${icon.file}`, png);
    console.log(`${icon.file}: ${icon.size}x${icon.size} from ${DRAWINGS[icon.drawing]}`, inspection);
  }
} finally {
  await browser.close();
}
