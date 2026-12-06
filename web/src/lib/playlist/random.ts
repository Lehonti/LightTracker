const TWO_TO_THE_32 = 4_294_967_296;

// SplitMix32 (bryc/code): full-period Weyl sequence + MurmurHash3 fmix32, yields [0, 1).
function splitMix32(seed: number): () => number {
  let state = seed | 0;
  return () => {
    state = (state + 0x9e3779b9) | 0;
    let mixed = state ^ (state >>> 15);
    mixed = Math.imul(mixed, 0x85ebca6b);
    mixed ^= mixed >>> 13;
    mixed = Math.imul(mixed, 0xc2b2ae35);
    mixed ^= mixed >>> 16;
    return (mixed >>> 0) / TWO_TO_THE_32;
  };
}

/** Deterministic permutation using the low 32 bits of safe-integer seed; throws on non-safe-integer seeds. */
export function shuffled<T>(items: readonly T[], seed: number): readonly T[] {
  if (!Number.isSafeInteger(seed)) throw new Error(`a shuffle seed is a safe integer, not ${seed}`);
  const draw = splitMix32(seed);
  const result: T[] = [];
  // Inside-out Fisher-Yates via splice avoids indexed reads that conflate T=undefined with out-of-bounds.
  for (const item of items) {
    const slot = Math.floor(draw() * (result.length + 1));
    result.push(...result.splice(slot, 1, item));
  }
  return result;
}
