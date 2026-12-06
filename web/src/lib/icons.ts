// Source of truth for manifest icons and scripts/icons.ts (committed PNGs in web/public/).

export const DRAWINGS = {
  tile: 'web/public/icon.svg',
  /** Full-bleed maskable art kept inside the centered 40%-radius safe circle. */
  fullBleed: 'web/src/icons/icon-maskable.svg',
  monochrome: 'web/src/icons/icon-monochrome.svg',
} as const;

export type Drawing = keyof typeof DRAWINGS;

interface PngIcon {
  readonly file: string;
  readonly drawing: Drawing;
  readonly size: number;
}

export const MANIFEST_PNGS = [
  { file: 'icon-192.png', drawing: 'tile', size: 192, purpose: 'any' },
  { file: 'icon-512.png', drawing: 'tile', size: 512, purpose: 'any' },
  { file: 'icon-maskable-512.png', drawing: 'fullBleed', size: 512, purpose: 'maskable' },
  { file: 'icon-monochrome-512.png', drawing: 'monochrome', size: 512, purpose: 'monochrome' },
] as const satisfies readonly (PngIcon & { readonly purpose: 'any' | 'maskable' | 'monochrome' })[];

/** Opaque full-bleed 180px tile (iOS rounds corners itself). */
export const APPLE_TOUCH_ICON = { file: 'apple-touch-icon.png', drawing: 'fullBleed', size: 180 } as const satisfies PngIcon;

export const PNG_ICONS: readonly PngIcon[] = [...MANIFEST_PNGS, APPLE_TOUCH_ICON];
