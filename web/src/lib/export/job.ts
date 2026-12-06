import { BYTES_PER_KB, BYTES_PER_MB } from '../app/words.ts';
import type { ModFilter, InterpolationMode, PlayAs } from '../engine/protocol.ts';
import { songTitle } from '../module.ts';
import { PRODUCT } from '../product.ts';
import { unreachable } from '../result.ts';

type Mp3SampleRate = 32000 | 44100 | 48000;
const WAV_HEADER_BYTES = 44;
const WAV_BYTES_PER_FRAME = 4;

/** 48 kHz export rate; matches inspect.ts measurement rate so frame counts align. */
export const EXPORT_RATE: Mp3SampleRate = 48000;

/** Dialog display order; parsed by crates/lighttracker-encoders/src/format.rs. */
export const FORMATS = ['wav', 'flac', 'mp3', 'ogg'] as const;
export type Format = (typeof FORMATS)[number];

interface FormatRow {
  readonly name: string;
  readonly line: string;
  readonly mimeType: string;
  readonly extension: string;
  readonly bytesPerFrame: number;
  readonly headerBytes: number;
}

// 320 kbit/s CBR matching the Rust MP3 encoder; empirical averages for FLAC (55%) and Vorbis q10 (~430 kbit/s).
const MP3_BITS_PER_SECOND = 320_000;
const FLAC_SHARE_OF_WAV = 0.55;
const VORBIS_BITS_PER_SECOND = 430_000;

/** Parsed by crates/lighttracker-encoders/src/format.rs. */
export const FORMAT_TABLE = {
  wav: {
    name: 'WAV',
    line: 'Lossless. The largest file.',
    mimeType: 'audio/wav',
    extension: '.wav',
    bytesPerFrame: WAV_BYTES_PER_FRAME,
    headerBytes: WAV_HEADER_BYTES,
  },
  flac: {
    name: 'FLAC',
    line: 'Lossless, about half the size of WAV.',
    mimeType: 'audio/flac',
    extension: '.flac',
    bytesPerFrame: FLAC_SHARE_OF_WAV * WAV_BYTES_PER_FRAME,
    headerBytes: 0,
  },
  mp3: {
    name: 'MP3',
    line: 'Compressed, at its highest quality. Plays everywhere.',
    mimeType: 'audio/mpeg',
    extension: '.mp3',
    bytesPerFrame: MP3_BITS_PER_SECOND / 8 / EXPORT_RATE,
    headerBytes: 0,
  },
  ogg: {
    name: 'Ogg Vorbis',
    line: 'Compressed, at its highest quality.',
    mimeType: 'audio/ogg',
    extension: '.ogg',
    bytesPerFrame: VORBIS_BITS_PER_SECOND / 8 / EXPORT_RATE,
    headerBytes: 0,
  },
} as const satisfies Record<Format, FormatRow>;

/** Exact byte count for WAV, estimate for compressed formats, at EXPORT_RATE. */
export function estimatedBytes(format: Format, seconds: number): number {
  const row = FORMAT_TABLE[format];
  return row.headerBytes + Math.round(Math.round(seconds * EXPORT_RATE) * row.bytesPerFrame);
}

/** Rounded size label ("about 61 MB", "about 4.2 MB", or "about 820 KB"). */
export function sizeWords(bytes: number): string {
  const tenths = Math.round((bytes / BYTES_PER_MB) * 10);
  if (tenths >= 100) return `about ${Math.round(bytes / BYTES_PER_MB)} MB`;
  if (tenths >= 10) return `about ${(tenths / 10).toFixed(1)} MB`;
  return `about ${Math.max(1, Math.round(bytes / BYTES_PER_KB))} KB`;
}

// Windows/POSIX disallowed characters plus control codes; trailing dots/spaces and reserved names are handled in safeStem.
const REFUSED = /[/\\:*?"<>|\p{Cc}]/gu;
const WINDOWS_RESERVED = /^(?:con|prn|aux|nul|com[0-9\u00b9\u00b2\u00b3]|lpt[0-9\u00b9\u00b2\u00b3])$/i;
const UTF8 = new TextEncoder();
// Code-point cap (avoids splitting surrogate pairs).
const MAX_NAME_CHARACTERS = 120;
// UTF-8 byte cap including suffix and extension (filesystem NAME_MAX).
const MAX_NAME_BYTES = 255;
// Reserve the longest extension so a song's stem stays identical across formats.
const MAX_EXTENSION_BYTES = Math.max(...FORMATS.map((format) => UTF8.encode(FORMAT_TABLE[format].extension).length));
const FALLBACK_NAME = 'song';

function withoutExtension(file: string): string {
  const dot = file.lastIndexOf('.');
  return dot < 0 ? file : file.slice(0, dot);
}

function subsongSuffix(subsong: number | undefined): string {
  return subsong === undefined || subsong === 0 ? '' : ` (song ${subsong + 1})`;
}

function trimToLimits(text: string, maxChars: number, maxBytes: number): string {
  if (maxChars <= 0 || maxBytes <= 0) return '';
  let chars = 0;
  let bytes = 0;
  let end = 0;
  for (const ch of text) {
    if (chars >= maxChars) break;
    const width = UTF8.encode(ch).length;
    if (bytes + width > maxBytes) break;
    chars += 1;
    bytes += width;
    end += ch.length;
  }
  return text.slice(0, end);
}

function safeStem(raw: string, maxChars: number, maxBytes: number): string {
  const cut = trimToLimits(raw, maxChars, maxBytes).replace(/[. ]+$/g, '').trimEnd();
  if (cut === '') return FALLBACK_NAME;
  const firstDot = cut.indexOf('.');
  const base = firstDot < 0 ? cut : cut.slice(0, firstDot);
  if (!WINDOWS_RESERVED.test(base)) return cut;
  const roomChars = Math.max(0, maxChars - 1);
  const roomBytes = Math.max(0, maxBytes - 1);
  return `_${trimToLimits(cut, roomChars, roomBytes).replace(/[. ]+$/g, '').trimEnd()}`;
}

/** Cross-platform filename (NFC, Windows-safe, <= 120 code points and <= 255 UTF-8 bytes); subsong is 0-based. */
export function fileName(title: string, file: string, format: Format, subsong = 0): string {
  const suffix = subsongSuffix(subsong);
  const source = songTitle(title, withoutExtension(file));
  const cleaned = source.toWellFormed().normalize('NFC').replace(REFUSED, '-').trim();
  const maxChars = Math.max(0, MAX_NAME_CHARACTERS - suffix.length);
  const maxBytes = Math.max(0, MAX_NAME_BYTES - UTF8.encode(suffix).length - MAX_EXTENSION_BYTES);
  const stem = safeStem(cleaned, maxChars, maxBytes);
  return `${stem}${suffix}${FORMAT_TABLE[format].extension}`;
}

export const ARCHIVE_NAME = `${PRODUCT.name} export.zip`;

// NFC + Unicode case fold (ß -> ss, final sigma ς -> σ) for case-insensitive filesystem collision checks.
function foldKey(name: string): string {
  return name.normalize('NFC').toLowerCase().replaceAll('\u00df', 'ss').replaceAll('\u03c2', '\u03c3').normalize('NFC');
}

/** Deduplicates names case-/NFC-insensitively with " (2)".. suffixes before the extension, capped at 255 UTF-8 bytes. */
export function uniquelyNamed<File extends { readonly name: string }>(files: readonly File[]): readonly File[] {
  const taken = new Set<string>();
  const nextCopy = new Map<string, number>();
  return files.map((file) => {
    const normalized = file.name.toWellFormed().normalize('NFC');
    const dot = normalized.lastIndexOf('.');
    const [rawStem, extension] = dot <= 0 ? [normalized, ''] : [normalized.slice(0, dot), normalized.slice(dot)];
    const extBytes = UTF8.encode(extension).length;
    const baseStem =
      UTF8.encode(normalized).length <= MAX_NAME_BYTES
        ? rawStem
        : safeStem(rawStem, Number.MAX_SAFE_INTEGER, Math.max(0, MAX_NAME_BYTES - extBytes));
    let name = `${baseStem}${extension}`;
    const baseKey = foldKey(name);
    if (taken.has(baseKey)) {
      let copy = nextCopy.get(baseKey) ?? 2;
      for (;;) {
        const suffix = ` (${copy})`;
        const suffixBytes = UTF8.encode(suffix).length;
        const roomBytes = Math.max(0, MAX_NAME_BYTES - extBytes - suffixBytes);
        const fittedStem =
          UTF8.encode(baseStem).length <= roomBytes
            ? baseStem
            : safeStem(baseStem, Number.MAX_SAFE_INTEGER, roomBytes);
        const candidate = `${fittedStem}${suffix}${extension}`;
        if (!taken.has(foldKey(candidate))) {
          name = candidate;
          nextCopy.set(baseKey, copy + 1);
          break;
        }
        copy += 1;
      }
    }
    taken.add(foldKey(name));
    return name === file.name ? file : { ...file, name };
  });
}

export interface SongNames {
  readonly title: string;
  readonly file: string;
  /** 0-based subsong index (default 0). */
  readonly subsong?: number;
}

function songName({ title, file, subsong }: SongNames): string {
  return `${songTitle(title, file)}${subsongSuffix(subsong)}`;
}

function songsWords(songs: readonly SongNames[]): string {
  const [first, ...others] = songs;
  if (first === undefined) throw new Error('an export of no songs');
  return others.length === 0 ? `‘${songName(first)}’` : `${songs.length} songs`;
}

/** Throws if songs is empty. */
export function exportTitle(songs: readonly SongNames[]): string {
  return `Export ${songsWords(songs)}`;
}

/** Floors done (0..1) to whole percent. */
export function percentWords(done: number): string {
  return `${Math.floor(done * 100)}%`;
}

/** at is 1-based. */
export function songProgressWords(at: number, count: number, song: SongNames): string {
  return `Song ${at} of ${count}: ${songName(song)}`;
}

/** Throws if songs is empty. */
export function stoppedWords(songs: readonly SongNames[]): string {
  return `Stopped exporting ${songsWords(songs)}.`;
}

export function exportedWords(songs: number, unread: readonly string[]): string {
  const [first, second, ...rest] = unread.map((file) => `‘${file}’`);
  if (first === undefined) return `Exported ${songs} ${songs === 1 ? 'song' : 'songs'}.`;
  const which = second === undefined ? first : rest.length === 0 ? `${first} and ${second}` : `${first} and ${unread.length - 1} others`;
  return `Exported ${songs - unread.length} of ${songs} songs; ${which} could not be read.`;
}

export type ExportFailure =
  | { readonly kind: 'engineUnavailable' }
  | { readonly kind: 'vorbisUnavailable' }
  | { readonly kind: 'unreadable' }
  | { readonly kind: 'stopped' };

export function exportFailureWords(reason: ExportFailure, songs: number): string {
  switch (reason.kind) {
    case 'engineUnavailable':
      return 'The audio engine could not be loaded.';
    case 'vorbisUnavailable':
      return 'This browser could not start the Ogg Vorbis encoder. The other formats still work.';
    case 'unreadable':
      return songs === 1 ? 'The browser could not read this song’s file.' : 'The browser could not read any of these songs’ files.';
    case 'stopped':
      return 'The export stopped on an error before the file was finished.';
    default:
      return unreachable(reason);
  }
}

export interface ExportFile {
  readonly name: string;
  readonly file: Blob;
  readonly muted: readonly number[];
  /** 0-based subsong index. */
  readonly song: number;
}

export interface ExportRequest {
  readonly kind: 'export';
  readonly job: number;
  /** Must be non-empty. */
  readonly songs: readonly ExportFile[];
  readonly format: Format;
  readonly interpolation: InterpolationMode;
  readonly modFilter: ModFilter;
  readonly playAs: PlayAs;
}

/** done is 0..1; unread holds ascending 0-based song indices (never all songs). */
export type ExportReply =
  | { readonly kind: 'exportProgress'; readonly job: number; readonly song: number; readonly done: number }
  | { readonly kind: 'exportDone'; readonly job: number; readonly file: Blob; readonly unread: readonly number[] }
  | { readonly kind: 'exportFailed'; readonly job: number; readonly reason: ExportFailure };
