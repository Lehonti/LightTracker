import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { screenshotPixels, SCREENSHOTS } from '../web/src/lib/screenshots.ts';
import { pngSize } from './support/png.ts';

test('every screenshot is committed, a PNG of the size the table declares', () => {
  for (const shot of SCREENSHOTS) {
    assert.deepEqual(pngSize(readFileSync(new URL(`../web/public/${shot.file}`, import.meta.url))), screenshotPixels(shot), shot.file);
  }
});
