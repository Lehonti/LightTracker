import type { Module } from '../../web/src/lib/module.ts';
import { specialFixtureBytes } from './corpus.ts';
import { getShippedHost } from './wasm-host.ts';

export const SHOWCASE_XM = ['showcase-lead.xm', 'showcase-wide.xm'] as const;
export const SHOWCASE_S3M = ['showcase-stereo.s3m', 'showcase-mono.s3m'] as const;

export type ShowcaseXmName = (typeof SHOWCASE_XM)[number];
export type ShowcaseS3mName = (typeof SHOWCASE_S3M)[number];
export type ShowcaseName = ShowcaseXmName | ShowcaseS3mName;

const cache = new Map<ShowcaseName, Uint8Array<ArrayBuffer>>();

export function showcaseModule(name: ShowcaseName): Uint8Array<ArrayBuffer> {
  let cached = cache.get(name);
  if (cached === undefined) {
    cached = specialFixtureBytes(name);
    cache.set(name, cached);
  }
  const copy = new Uint8Array(new ArrayBuffer(cached.byteLength));
  copy.set(cached);
  return copy;
}

export function showcaseParsed(name: ShowcaseName): Module {
  const opened = getShippedHost().openSong(showcaseModule(name));
  if (!opened.ok) throw new Error(`showcase module ${name} refused: ${JSON.stringify(opened.error)}`);
  try {
    return opened.value.facts().module;
  } finally {
    opened.value.free();
  }
}

export function showcaseMusic(
  name: ShowcaseName,
  seconds: number,
  sampleRate: number,
): { readonly left: Float32Array; readonly right: Float32Array } {
  const opened = getShippedHost().openSong(showcaseModule(name));
  if (!opened.ok) throw new Error(`showcase module ${name} refused: ${JSON.stringify(opened.error)}`);
  const frames = Math.round(seconds * sampleRate);
  const left = new Float32Array(frames);
  const right = new Float32Array(frames);
  let engine;
  try {
    engine = opened.value.engine({ sampleRate, mode: 'loop', snapshotFrames: 'none' });
  } finally {
    opened.value.free();
  }
  try {
    for (let offset = 0; offset < frames; offset += 128) {
      engine.render(left, right, Math.min(128, frames - offset), offset);
    }
    return { left, right };
  } finally {
    engine.free();
  }
}
