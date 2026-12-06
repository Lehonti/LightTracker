import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export interface PythonEntry {
  readonly name: string;
  readonly size: number;
  readonly compressedSize: number;
  readonly crc: number;
  readonly method: number;
  readonly flags: number;
  readonly offset: number;
  readonly extractVersion: number;
  readonly time: readonly number[];
  readonly sha256: string;
  readonly head: string;
}

const SCRIPT = `
import hashlib, io, json, sys, zipfile

class Holed(io.RawIOBase):
    """The archive's bytes with zeros in place of the files it leaves out: at its full length, written nowhere."""
    def __init__(self, data, holes):
        # Each hole is [at, size] in the archive's own offsets, in order; the data holds every byte outside them.
        self.data, self.holes, self.position = data, holes, 0
        self.length = len(data) + sum(size for _, size in holes)
    def readable(self):
        return True
    def seekable(self):
        return True
    def seek(self, offset, whence=0):
        self.position = {0: 0, 1: self.position, 2: self.length}[whence] + offset
        return self.position
    def tell(self):
        return self.position
    def byte(self, at):
        skipped = 0
        for start, size in self.holes:
            if at < start:
                break
            if at < start + size:
                return 0
            skipped += size
        return self.data[at - skipped]
    def readinto(self, buffer):
        count = max(0, min(len(buffer), self.length - self.position))
        for index in range(count):
            buffer[index] = self.byte(self.position + index)
        self.position += count
        return count

mode = sys.argv[1]
data = sys.stdin.buffer.read()
source = Holed(data, json.loads(sys.argv[2])) if mode == 'holes' else io.BytesIO(data)
whole = mode == 'read'
with zipfile.ZipFile(source) as archive:
    entries = []
    for info in archive.infolist():
        body = archive.read(info) if whole else b''
        entries.append({'name': info.filename, 'size': info.file_size, 'compressedSize': info.compress_size,
                        'crc': info.CRC, 'method': info.compress_type, 'flags': info.flag_bits,
                        'offset': info.header_offset, 'extractVersion': info.extract_version,
                        'time': list(info.date_time), 'sha256': hashlib.sha256(body).hexdigest() if whole else '',
                        'head': body[:64].hex()})
    print(json.dumps(entries))
`;

export interface Hole {
  readonly at: number;
  readonly bytes: number;
}

export function pythonEntries(archive: Uint8Array, mode: 'read' | 'list' | readonly Hole[]): readonly PythonEntry[] {
  const args = typeof mode === 'string' ? [mode, '[]'] : ['holes', JSON.stringify(mode.map((hole) => [hole.at, hole.bytes]))];
  const result = spawnSync('python3', ['-I', '-c', SCRIPT, ...args], { input: archive, maxBuffer: 1 << 26, encoding: 'utf8' });
  if (result.error !== undefined) throw new Error('python3 did not start', { cause: result.error });
  if (result.status !== 0 || result.stderr !== '') throw new Error(`python3's zipfile refused the archive (exit ${String(result.status)}): ${result.stderr}`);
  const parsed: unknown = JSON.parse(result.stdout);
  if (!Array.isArray(parsed)) throw new Error(`python3 printed ${result.stdout.slice(0, 200)}`);
  return parsed.map(entryOf);
}

function entryOf(raw: unknown): PythonEntry {
  if (typeof raw !== 'object' || raw === null) throw new Error(`python3 printed an entry that is not an object: ${JSON.stringify(raw)}`);
  const field = (key: string): unknown => (key in raw ? Reflect.get(raw, key) : undefined);
  const text = (key: string): string => {
    const value = field(key);
    if (typeof value !== 'string') throw new Error(`python3 printed ${key} as ${JSON.stringify(value)}`);
    return value;
  };
  const whole = (key: string): number => {
    const value = field(key);
    if (typeof value !== 'number' || !Number.isSafeInteger(value)) throw new Error(`python3 printed ${key} as ${JSON.stringify(value)}`);
    return value;
  };
  const listed = field('time');
  if (!Array.isArray(listed)) throw new Error(`python3 printed time as ${JSON.stringify(listed)}`);
  const parts: readonly unknown[] = listed;
  const time = parts.map((part) => {
    if (typeof part !== 'number') throw new Error(`python3 printed a time of ${JSON.stringify(listed)}`);
    return part;
  });
  return {
    name: text('name'),
    size: whole('size'),
    compressedSize: whole('compressedSize'),
    crc: whole('crc'),
    method: whole('method'),
    flags: whole('flags'),
    offset: whole('offset'),
    extractVersion: whole('extractVersion'),
    time,
    sha256: text('sha256'),
    head: text('head'),
  };
}

export async function infoZipTest(archive: Uint8Array): Promise<{ readonly status: number | null; readonly output: string } | undefined> {
  const folder = await mkdtemp(join(tmpdir(), 'lighttracker-zip-'));
  try {
    const path = join(folder, 'archive.zip');
    await writeFile(path, archive);
    // Pin the C locale so Ubuntu's Info-ZIP prints raw UTF-8 entry names (GPBF 0x0800) without CP866 transcoding.
    const result = spawnSync('unzip', ['-t', path], { encoding: 'utf8', env: { ...process.env, LC_ALL: 'C' } });
    if (result.error !== undefined) {
      if ('code' in result.error && result.error.code === 'ENOENT') return undefined;
      throw new Error('unzip did not start', { cause: result.error });
    }
    return { status: result.status, output: `${result.stdout}${result.stderr}` };
  } finally {
    await rm(folder, { recursive: true, force: true });
  }
}
