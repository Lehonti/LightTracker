import { specialFixtureBytes } from './corpus.ts';

export const S3M_ORDER_END = 255;

export const MULTI_SONG_ORDERS: readonly number[] = [0, 1, S3M_ORDER_END, 2, S3M_ORDER_END, 3, 4, 5];

export const MULTI_SONG_ROWS = 32;

export const MULTI_SONG_PATTERNS: readonly (readonly number[])[] = [[0, 1], [2], [3, 4, 5]];

export const MULTI_SONG_TITLE = 'Three songs';

export function multiSongS3m(): Uint8Array<ArrayBuffer> {
  return specialFixtureBytes('multi-song.s3m');
}

export function multiSongReorderedS3m(): Uint8Array<ArrayBuffer> {
  return specialFixtureBytes('multi-song-reordered.s3m');
}
