import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export type Container = 'wav' | 'flac' | 'ogg' | 'mp3';

export interface Stereo<Samples> {
  readonly left: Samples;
  readonly right: Samples;
}

export type StereoPcm = Stereo<Float32Array>;

function run(command: 'ffmpeg' | 'ffprobe', args: readonly string[], input: Uint8Array): Uint8Array {
  const result = spawnSync(command, args, { input, maxBuffer: 1 << 30 });
  if (result.error !== undefined) throw new Error(`${command} did not start`, { cause: result.error });
  const stderr = result.stderr.toString('utf8');
  if (result.status !== 0 || stderr !== '') throw new Error(`${command} ${args.join(' ')} exited ${String(result.status)}: ${stderr}`);
  return new Uint8Array(result.stdout);
}

// -err_detect crccheck errors on FLAC CRC-16 mismatches; -map 0 rejects non-audio streams.
export function decode(bytes: Uint8Array, container: Container, format: 's16'): Stereo<Int16Array>;
export function decode(bytes: Uint8Array, container: Container, format: 'f32'): StereoPcm;
export function decode(bytes: Uint8Array, container: Container, format: 's16' | 'f32'): Stereo<Int16Array> | StereoPcm {
  const args = ['-v', 'error', '-err_detect', 'crccheck', '-f', container, '-i', '-', '-map', '0', '-f', `${format}le`, '-'];
  const raw = run('ffmpeg', args, bytes);
  const sampleBytes = format === 's16' ? 2 : 4;
  if (raw.length % (2 * sampleBytes) !== 0) throw new Error(`ffmpeg returned ${raw.length} bytes, not whole stereo ${format} frames`);
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  const length = raw.length / (2 * sampleBytes);
  if (format === 's16') {
    const channel = (offset: number): Int16Array => Int16Array.from({ length }, (_, frame) => view.getInt16(4 * frame + offset, true));
    return { left: channel(0), right: channel(2) };
  }
  const channel = (offset: number): Float32Array => Float32Array.from({ length }, (_, frame) => view.getFloat32(8 * frame + offset, true));
  return { left: channel(0), right: channel(4) };
}

export interface Probed {
  readonly codecName: string;
  readonly sampleRate: number;
  readonly channels: number;
  readonly bitRate: number | undefined;
  readonly frames: number;
}

function decimal(value: unknown, name: string): number | undefined {
  if (value === 'N/A') return undefined;
  if (typeof value === 'string' && /^\d+$/.test(value)) return Number(value);
  throw new Error(`ffprobe printed ${name} as ${JSON.stringify(value)}`);
}

// -show_optional_fields always prints "N/A" for absent fields so missing entries error.
export function probe(bytes: Uint8Array, container: Container): Probed {
  const entries = 'stream=codec_type,codec_name,sample_rate,channels,bit_rate,nb_read_frames';
  const args = ['-v', 'error', '-f', container, '-count_frames', '-show_optional_fields', 'always', '-show_entries', entries, '-of', 'json', 'pipe:0'];
  const parsed: unknown = JSON.parse(new TextDecoder().decode(run('ffprobe', args, bytes)));
  const streams = typeof parsed === 'object' && parsed !== null && 'streams' in parsed ? parsed.streams : undefined;
  if (!Array.isArray(streams) || streams.length !== 1) throw new Error(`ffprobe did not find exactly one stream: ${JSON.stringify(parsed)}`);
  const stream: unknown = streams[0];
  if (typeof stream !== 'object' || stream === null) throw new Error('ffprobe printed a stream that is not an object');
  const type = 'codec_type' in stream ? stream.codec_type : undefined;
  const codecName = 'codec_name' in stream ? stream.codec_name : undefined;
  const channels = 'channels' in stream ? stream.channels : undefined;
  const sampleRate = decimal('sample_rate' in stream ? stream.sample_rate : undefined, 'sample_rate');
  const bitRate = decimal('bit_rate' in stream ? stream.bit_rate : undefined, 'bit_rate');
  const frames = decimal('nb_read_frames' in stream ? stream.nb_read_frames : undefined, 'nb_read_frames');
  if (type !== 'audio' || typeof codecName !== 'string' || typeof channels !== 'number' || sampleRate === undefined)
    throw new Error(`ffprobe's stream is not as expected: ${JSON.stringify(stream)}`);
  // ffprobe reports 0 frames as "N/A".
  return { codecName, sampleRate, channels, bitRate, frames: frames ?? 0 };
}

export function encodeLame(pcm: StereoPcm, sampleRate: number): Uint8Array {
  const frames = pcm.left.length;
  const raw = new Uint8Array(frames * 8);
  const view = new DataView(raw.buffer);
  for (let frame = 0; frame < frames; frame++) {
    view.setFloat32(frame * 8, pcm.left[frame] ?? 0, true);
    view.setFloat32(frame * 8 + 4, pcm.right[frame] ?? 0, true);
  }
  const args = ['-v', 'error', '-f', 'f32le', '-ar', String(sampleRate), '-ac', '2', '-i', '-'];
  return run('ffmpeg', [...args, '-c:a', 'libmp3lame', '-b:a', '320k', '-f', 'mp3', '-'], raw);
}

// In-place radix-2 FFT (power-of-two length); inverse omits 1/n scaling.
export function fft(re: Float64Array, im: Float64Array, inverse: boolean): void {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; (j & bit) !== 0; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      const r = re[i] ?? 0;
      re[i] = re[j] ?? 0;
      re[j] = r;
      const m = im[i] ?? 0;
      im[i] = im[j] ?? 0;
      im[j] = m;
    }
  }
  const cosines = Float64Array.from({ length: n / 2 }, (_, k) => Math.cos((2 * Math.PI * k) / n));
  const sines = Float64Array.from({ length: n / 2 }, (_, k) => (inverse ? 1 : -1) * Math.sin((2 * Math.PI * k) / n));
  for (let size = 2; size <= n; size <<= 1) {
    const stride = n / size;
    for (let start = 0; start < n; start += size) {
      for (let k = 0; k < size / 2; k++) {
        const wr = cosines[k * stride] ?? 0;
        const wi = sines[k * stride] ?? 0;
        const a = start + k;
        const b = a + size / 2;
        const br = re[b] ?? 0;
        const bi = im[b] ?? 0;
        const tr = br * wr - bi * wi;
        const ti = br * wi + bi * wr;
        re[b] = (re[a] ?? 0) - tr;
        im[b] = (im[a] ?? 0) - ti;
        re[a] = (re[a] ?? 0) + tr;
        im[a] = (im[a] ?? 0) + ti;
      }
    }
  }
}

// Packs L/R as Re/Im so Re(conj(in) * out) sums both channels' cross-correlations.
export function alignmentLag(input: StereoPcm, output: StereoPcm, maxLag: number): number {
  let size = 1;
  while (size < Math.max(input.left.length, output.left.length) + maxLag) size <<= 1;
  const inRe = new Float64Array(size);
  const inIm = new Float64Array(size);
  const outRe = new Float64Array(size);
  const outIm = new Float64Array(size);
  inRe.set(input.left);
  inIm.set(input.right);
  outRe.set(output.left);
  outIm.set(output.right);
  fft(inRe, inIm, false);
  fft(outRe, outIm, false);
  for (let k = 0; k < size; k++) {
    const ar = inRe[k] ?? 0;
    const ai = -(inIm[k] ?? 0);
    const br = outRe[k] ?? 0;
    const bi = outIm[k] ?? 0;
    inRe[k] = ar * br - ai * bi;
    inIm[k] = ar * bi + ai * br;
  }
  fft(inRe, inIm, true);
  let best = 0;
  let bestValue = -Infinity;
  for (let lag = -maxLag; lag <= maxLag; lag++) {
    const value = inRe[(lag + size) % size] ?? 0;
    if (value > bestValue) {
      bestValue = value;
      best = lag;
    }
  }
  return best;
}

export function snrDb(input: StereoPcm, output: StereoPcm, lag: number): number {
  let signal = 0;
  let noise = 0;
  for (const [x, y] of [[input.left, output.left], [input.right, output.right]] as const) {
    for (let n = 0; n < x.length; n++) {
      const a = x[n] ?? 0;
      const e = a - (y[n + lag] ?? 0);
      signal += a * a;
      noise += e * e;
    }
  }
  return 10 * Math.log10(signal / noise);
}

// libopenmpt seeks inside its input (impossible on a pipe), so stage bytes in a temp file.
export function renderTracker(bytes: Uint8Array, sampleRate: number): StereoPcm {
  const directory = mkdtempSync(join(tmpdir(), 'lighttracker-module-'));
  try {
    const file = join(directory, 'module');
    writeFileSync(file, bytes);
    const raw = run('ffmpeg', ['-v', 'error', '-f', 'libopenmpt', '-i', file, '-ar', String(sampleRate), '-ac', '2', '-f', 'f32le', '-'], new Uint8Array(0));
    if (raw.length % 8 !== 0) throw new Error(`ffmpeg returned ${raw.length} bytes, not whole stereo f32 frames`);
    const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
    const length = raw.length / 8;
    const channel = (offset: number): Float32Array => Float32Array.from({ length }, (_, frame) => view.getFloat32(8 * frame + offset, true));
    return { left: channel(0), right: channel(4) };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

// Uses libopenmpt's own -sample_rate instead of resampling a 48 kHz render with -ar.
export function renderTrackerAt(bytes: Uint8Array, sampleRate: number): StereoPcm {
  const directory = mkdtempSync(join(tmpdir(), 'lighttracker-module-'));
  try {
    const file = join(directory, 'module');
    writeFileSync(file, bytes);
    const raw = run('ffmpeg', ['-v', 'error', '-f', 'libopenmpt', '-sample_rate', String(sampleRate), '-i', file, '-ac', '2', '-f', 'f32le', '-'], new Uint8Array(0));
    if (raw.length % 8 !== 0) throw new Error(`ffmpeg returned ${raw.length} bytes, not whole stereo f32 frames`);
    const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
    const length = raw.length / 8;
    const channel = (offset: number): Float32Array => Float32Array.from({ length }, (_, frame) => view.getFloat32(8 * frame + offset, true));
    return { left: channel(0), right: channel(4) };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

export function renderedFramesAt(bytes: Uint8Array, sampleRate: number): number {
  return renderTrackerAt(bytes, sampleRate).left.length;
}
