// Canvas gradients interpolate unpremultiplied, so fading to 'transparent' passes through dark gray;
// parse channels to fade to alpha 0 of the same RGB.
import { err, ok, type Result } from '../result.ts';

/** sRGB color: RGB 0..255, alpha 0..1. */
export interface Color {
  readonly red: number;
  readonly green: number;
  readonly blue: number;
  readonly alpha: number;
}

type ColorError =
  | { readonly kind: 'unknownForm'; readonly text: string }
  | { readonly kind: 'outOfRange'; readonly text: string };

const HEX = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const NUMBER = String.raw`[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?`;
const ALPHA = String.raw`${NUMBER}%?`;
const COMMAS = new RegExp(String.raw`^rgba?\(\s*(${NUMBER})\s*,\s*(${NUMBER})\s*,\s*(${NUMBER})\s*(?:,\s*(${ALPHA})\s*)?\)$`, 'i');
const SPACES = new RegExp(String.raw`^rgba?\(\s*(${NUMBER})\s+(${NUMBER})\s+(${NUMBER})\s*(?:/\s*(${ALPHA})\s*)?\)$`, 'i');

/** Parses #rgb/#rgba/#rrggbb/#rrggbbaa and rgb()/rgba() (0..255, alpha 0..1 or %); rejects other forms and out-of-range channels. */
export function parseColor(text: string): Result<Color, ColorError> {
  const trimmed = text.trim();
  const hex = HEX.exec(trimmed)?.[1];
  if (hex !== undefined) return ok(fromHex(hex));
  const parts = COMMAS.exec(trimmed) ?? SPACES.exec(trimmed);
  if (parts === null) return err({ kind: 'unknownForm', text: trimmed });
  const [, red = '', green = '', blue = '', alpha] = parts;
  const channels = [Number(red), Number(green), Number(blue)] as const;
  const opacity = alpha === undefined ? 1 : alpha.endsWith('%') ? Number(alpha.slice(0, -1)) / 100 : Number(alpha);
  if (channels.some((channel) => !(channel >= 0 && channel <= 255)) || !(opacity >= 0 && opacity <= 1)) {
    return err({ kind: 'outOfRange', text: trimmed });
  }
  return ok({ red: channels[0], green: channels[1], blue: channels[2], alpha: opacity });
}

function fromHex(digits: string): Color {
  const long = digits.length <= 4 ? digits.replace(/[0-9a-f]/gi, (digit) => digit + digit) : digits;
  const pair = (index: number): number => Number.parseInt(long.slice(index * 2, index * 2 + 2), 16);
  return { red: pair(0), green: pair(1), blue: pair(2), alpha: long.length === 8 ? pair(3) / 255 : 1 };
}

/** Formats `color` as `rgba()` with alpha scaled by `opacity` (0..1). */
export function cssColor(color: Color, opacity: number): string {
  return `rgba(${color.red}, ${color.green}, ${color.blue}, ${color.alpha * opacity})`;
}
