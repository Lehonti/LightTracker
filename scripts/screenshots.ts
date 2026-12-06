import assert from 'node:assert/strict';
import { mkdir, stat, writeFile } from 'node:fs/promises';
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { screenshotPixels, SCREENSHOTS } from '../web/src/lib/screenshots.ts';
import { inkOnStage } from '../test/e2e/page.ts';
import { serve } from '../test/e2e/serve.ts';
import { pngSize } from '../test/support/png.ts';

const ROOT = fileURLToPath(new URL('../', import.meta.url));
const DIST = `${ROOT}web/dist/`;

// Demo chorus starts at order 03/05.
const CHORUS_ORDER = '03/05';
const CHORUS_ROWS: readonly string[] = ['01', '02'];

for (const file of ['index.html', 'demo.xm']) {
  await stat(`${DIST}${file}`).catch((error: unknown) => {
    throw new Error(`web/dist/${file} is missing: run npm run build first`, { cause: error });
  });
}

const { server, site } = await serve(DIST, '/', 0);
try {
  const browser = await chromium.launch();
  try {
    for (const shot of SCREENSHOTS) {
      const context = await browser.newContext({ viewport: shot.viewport, deviceScaleFactor: shot.scale, colorScheme: 'dark' });
      try {
        const page = await context.newPage();
        await page.goto(site);
        await page.waitForFunction(() => document.fonts.status === 'loaded');
        await page.click('#welcome-demo');
        await page.locator('#play-button[aria-label="Pause"]').waitFor();
        await page.waitForFunction(
          ([order, rows]) =>
            document.getElementById('telemetry-order')?.textContent === order && rows.includes(document.getElementById('telemetry-row')?.textContent ?? ''),
          [CHORUS_ORDER, CHORUS_ROWS] as const,
          { timeout: 60_000, polling: 'raf' },
        );
        const png = await page.screenshot({ type: 'png' });
        const ink = await inkOnStage(page);
        assert.ok(ink > 0.05, `${shot.file}: the lanes are drawn (${(100 * ink).toFixed(1)}% of the stage)`);
        assert.deepEqual(pngSize(png), screenshotPixels(shot), `${shot.file}: the size the table declares`);
        const target = `${ROOT}web/public/${shot.file}`;
        await mkdir(dirname(target), { recursive: true });
        await writeFile(target, png);
        console.log(`${shot.file}: ${pngSize(png).width}x${pngSize(png).height}, ${png.length} bytes, ${(100 * ink).toFixed(1)}% of the stage drawn`);
      } finally {
        await context.close();
      }
    }
  } finally {
    await browser.close();
  }
} finally {
  server.close();
}
