import { specialFixtureBytes } from './corpus.ts';

export const MOD_FILTER_ID_END = '-the-mod-filter';

export function modFilterSong(): Uint8Array<ArrayBuffer> {
  return specialFixtureBytes('mod-filter.mod');
}

// M.K. MOD header: title(20) + 31*sample(30) + len/restart(2) + orders(128) + tag(4).
const PATTERNS_AT = 20 + 31 * 30 + 2 + 128 + 4;
const ORDERS_AT = 20 + 31 * 30 + 2;
const PATTERN_BYTES = 64 * 4 * 4;

// Rewrites every E00 (LED filter on) to E01 (off); 4-byte MOD cell has effect in byte 2 low nibble, param in byte 3.
export function ledKeptDark(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(new ArrayBuffer(bytes.byteLength));
  out.set(bytes);
  const patterns = Math.max(...out.subarray(ORDERS_AT, ORDERS_AT + 128)) + 1;
  let lit = 0;
  for (let at = PATTERNS_AT; at < PATTERNS_AT + patterns * PATTERN_BYTES; at += 4) {
    if (((out[at + 2] ?? 0) & 0x0f) === 0x0e && out[at + 3] === 0x00) {
      out[at + 3] = 0x01;
      lit++;
    }
  }
  if (lit === 0) throw new Error('the file holds no E00');
  return out;
}
