// Manifest screenshots table shared with scripts/screenshots.ts (committed PNGs in web/public/).
import { PRODUCT } from './product.ts';

interface Screenshot {
  readonly file: string;
  readonly viewport: { readonly width: number; readonly height: number };
  readonly scale: number;
  readonly formFactor: 'wide' | 'narrow';
  readonly label: string;
}

export const SCREENSHOTS = [
  {
    file: 'screenshots/wide.png',
    viewport: { width: 1280, height: 720 },
    scale: 1,
    formFactor: 'wide',
    label: "The song's patterns as lanes of light, with the playlist",
  },
  { file: 'screenshots/narrow.png', viewport: { width: 540, height: 960 }, scale: 2, formFactor: 'narrow', label: `${PRODUCT.name} on a phone` },
] as const satisfies readonly Screenshot[];

/** Physical image dimensions (viewport * scale). */
export function screenshotPixels(shot: Screenshot): { readonly width: number; readonly height: number } {
  return { width: shot.viewport.width * shot.scale, height: shot.viewport.height * shot.scale };
}
