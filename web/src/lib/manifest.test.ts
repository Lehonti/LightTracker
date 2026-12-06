import assert from 'node:assert/strict';
import { test } from 'node:test';
import { READ_TRACKERS_WORDS } from './formats.ts';
import { webManifest } from './manifest.ts';
import { GROUND, PRODUCT } from './product.ts';

const served = (base: string): unknown => JSON.parse(JSON.stringify(webManifest(base)));

test('under /LightTracker/, every field is the one packagers and browsers are promised, and no other', () => {
  assert.deepEqual(served('/LightTracker/'), {
    id: '/LightTracker/',
    name: PRODUCT.name,
    short_name: PRODUCT.name,
    description: PRODUCT.description,
    lang: 'en',
    dir: 'ltr',
    start_url: '/LightTracker/',
    scope: '/LightTracker/',
    display: 'standalone',
    display_override: ['window-controls-overlay'],
    background_color: GROUND.dark,
    theme_color: GROUND.dark,
    categories: ['music', 'entertainment'],
    icons: [
      { src: '/LightTracker/icon.svg', sizes: 'any', type: 'image/svg+xml', purpose: 'any' },
      { src: '/LightTracker/icon-192.png', sizes: '192x192', type: 'image/png', purpose: 'any' },
      { src: '/LightTracker/icon-512.png', sizes: '512x512', type: 'image/png', purpose: 'any' },
      { src: '/LightTracker/icon-maskable-512.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
      { src: '/LightTracker/icon-monochrome-512.png', sizes: '512x512', type: 'image/png', purpose: 'monochrome' },
    ],
    screenshots: [
      {
        src: '/LightTracker/screenshots/wide.png',
        sizes: '1280x720',
        type: 'image/png',
        form_factor: 'wide',
        label: "The song's patterns as lanes of light, with the playlist",
      },
      { src: '/LightTracker/screenshots/narrow.png', sizes: '1080x1920', type: 'image/png', form_factor: 'narrow', label: 'LightTracker on a phone' },
    ],
    shortcuts: [
      {
        name: 'Play the demo song',
        url: '/LightTracker/?demo',
        icons: [{ src: '/LightTracker/icon-192.png', sizes: '192x192', type: 'image/png', purpose: 'any' }],
      },
    ],
    file_handlers: [
      {
        action: '/LightTracker/',
        accept: { 'audio/x-xm': ['.xm'], 'audio/x-s3m': ['.s3m'], 'audio/x-mtm': ['.mtm'], 'audio/x-stm': ['.stm'], 'audio/x-ult': ['.ult'], 'audio/x-far': ['.far'], 'audio/x-it': ['.it'], 'audio/x-mod': ['.mod'], 'audio/x-669': ['.669'] },
      },
    ],
    launch_handler: { client_mode: 'focus-existing' },
  });
});

test('at the root, the same manifest names the root', () => {
  const manifest = webManifest('/');
  assert.deepEqual([manifest.id, manifest.start_url, manifest.scope, manifest.file_handlers[0]?.action], ['/', '/', '/', '/']);
  assert.deepEqual(manifest.icons.map((icon) => icon.src), [
    '/icon.svg',
    '/icon-192.png',
    '/icon-512.png',
    '/icon-maskable-512.png',
    '/icon-monochrome-512.png',
  ]);
  assert.deepEqual(manifest.screenshots.map((shot) => shot.src), ['/screenshots/wide.png', '/screenshots/narrow.png']);
  assert.equal(manifest.shortcuts[0]?.url, '/?demo');
  assert.equal(manifest.shortcuts[0]?.icons[0]?.src, '/icon-192.png');
});

test('the grounds are the ones the page and the manifest share, dark first', () => {
  assert.deepEqual(GROUND, { dark: '#04070a', light: '#d9dfcc' });
  assert.equal(PRODUCT.name.length <= 12, true, 'a home screen shows a short name of 12 characters whole');
  assert.ok(
    PRODUCT.description.startsWith('A tracker-module player: ') &&
      PRODUCT.description.includes(READ_TRACKERS_WORDS) &&
      PRODUCT.description.endsWith('Nothing leaves your device.'),
    `unexpected product description: ${PRODUCT.description}`,
  );
});

test('a base without its slashes is refused, never joined into a broken URL', () => {
  for (const base of ['', 'LightTracker/', '/LightTracker', 'LightTracker']) {
    assert.throws(() => webManifest(base), /must start and end with '\/'/, base);
  }
});
