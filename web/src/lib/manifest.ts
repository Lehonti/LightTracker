// Chrome resolves manifest id against the origin, so id and all URLs must include the deploy base path.
import { FILE_TYPES, READ_FORMATS } from './formats.ts';
import { MANIFEST_PNGS } from './icons.ts';
import { GROUND, PRODUCT } from './product.ts';
import { screenshotPixels, SCREENSHOTS } from './screenshots.ts';

interface ManifestIcon {
  readonly src: string;
  readonly sizes: string;
  readonly type: 'image/svg+xml' | 'image/png';
  readonly purpose: 'any' | 'maskable' | 'monochrome';
}

interface ManifestScreenshot {
  readonly src: string;
  readonly sizes: string;
  readonly type: 'image/png';
  readonly form_factor: 'wide' | 'narrow';
  readonly label: string;
}

interface ManifestShortcut {
  readonly name: string;
  readonly url: string;
  readonly icons: readonly ManifestIcon[];
}

interface WebManifest {
  readonly id: string;
  readonly name: string;
  readonly short_name: string;
  readonly description: string;
  readonly lang: 'en';
  readonly dir: 'ltr';
  readonly start_url: string;
  readonly scope: string;
  readonly display: 'standalone';
  readonly display_override: readonly ['window-controls-overlay'];
  readonly background_color: string;
  readonly theme_color: string;
  readonly categories: readonly string[];
  readonly icons: readonly ManifestIcon[];
  readonly screenshots: readonly ManifestScreenshot[];
  readonly shortcuts: readonly ManifestShortcut[];
  readonly file_handlers: readonly {
    readonly action: string;
    readonly accept: Readonly<Record<string, readonly string[]>>;
  }[];
  readonly launch_handler: { readonly client_mode: 'focus-existing' };
}

/** base must start and end with '/' (e.g. '/' or '/LightTracker/'); throws otherwise. */
export function webManifest(base: string): WebManifest {
  if (!base.startsWith('/') || !base.endsWith('/')) throw new Error(`the base path must start and end with '/': '${base}'`);
  const shortcutIcon = MANIFEST_PNGS[0];
  return {
    id: base,
    name: PRODUCT.name,
    short_name: PRODUCT.name,
    description: PRODUCT.description,
    lang: 'en',
    dir: 'ltr',
    start_url: base,
    scope: base,
    display: 'standalone',
    display_override: ['window-controls-overlay'],
    background_color: GROUND.dark,
    theme_color: GROUND.dark,
    categories: ['music', 'entertainment'],
    icons: [
      { src: `${base}icon.svg`, sizes: 'any', type: 'image/svg+xml', purpose: 'any' },
      ...MANIFEST_PNGS.map((icon) => ({ src: `${base}${icon.file}`, sizes: `${icon.size}x${icon.size}`, type: 'image/png' as const, purpose: icon.purpose })),
    ],
    screenshots: SCREENSHOTS.map((shot) => {
      const { width, height } = screenshotPixels(shot);
      return { src: `${base}${shot.file}`, sizes: `${width}x${height}`, type: 'image/png', form_factor: shot.formFactor, label: shot.label };
    }),
    shortcuts: [
      {
        name: 'Play the demo song',
        url: `${base}?demo`,
        icons: [{ src: `${base}${shortcutIcon.file}`, sizes: `${shortcutIcon.size}x${shortcutIcon.size}`, type: 'image/png', purpose: shortcutIcon.purpose }],
      },
    ],
    file_handlers: [{ action: base, accept: Object.fromEntries(READ_FORMATS.map((format) => [FILE_TYPES[format].mediaTypes[0], [FILE_TYPES[format].extension]])) }],
    launch_handler: { client_mode: 'focus-existing' },
  };
}
