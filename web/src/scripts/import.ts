import type { Candidate } from '../lib/import/plan.ts';

export interface Found extends Candidate {
  readonly file: File;
}

const MAX_DEPTH = 16;
const MAX_ENTRIES = 20000;

export interface Walk {
  readonly found: readonly Found[];
  /** Count of files or folders the browser refused to read. */
  readonly unreadable: number;
}

function found(file: File, path: string): Found {
  return { file, name: file.name, path, bytes: file.size };
}

export function fromFiles(files: Iterable<File>): Walk {
  const list = [...files];
  return { found: list.map((file) => found(file, file.webkitRelativePath === '' ? file.name : file.webkitRelativePath)), unreadable: 0 };
}

function fileOf(entry: FileSystemFileEntry): Promise<File | undefined> {
  return new Promise((resolve) => {
    entry.file(resolve, () => { resolve(undefined); });
  });
}

// FileSystemDirectoryReader yields batches until an empty array.
function batchOf(reader: FileSystemDirectoryReader): Promise<FileSystemEntry[] | undefined> {
  return new Promise((resolve) => {
    reader.readEntries(resolve, () => { resolve(undefined); });
  });
}

function isFile(entry: FileSystemEntry): entry is FileSystemFileEntry {
  return entry.isFile;
}

function isDirectory(entry: FileSystemEntry): entry is FileSystemDirectoryEntry {
  return entry.isDirectory;
}

/** Walks dropped files/folders. Must be called synchronously inside the drop handler: browsers clear DataTransfer items after it returns. */
export async function fromDrop(data: DataTransfer): Promise<Walk> {
  const roots: FileSystemEntry[] = [];
  const loose: File[] = [];
  for (const item of [...data.items]) {
    if (item.kind !== 'file') continue;
    const entry = item.webkitGetAsEntry();
    if (entry !== null) roots.push(entry);
    else {
      const file = item.getAsFile();
      if (file !== null) loose.push(file);
    }
  }
  const files = loose.map((file) => found(file, file.name));
  let unreadable = 0;
  let visited = 0;
  const walk = async (entry: FileSystemEntry, path: string, depth: number): Promise<void> => {
    if (visited >= MAX_ENTRIES || depth > MAX_DEPTH) return;
    visited += 1;
    const here = path === '' ? entry.name : `${path}/${entry.name}`;
    if (isFile(entry)) {
      const file = await fileOf(entry);
      if (file === undefined) unreadable += 1;
      else files.push(found(file, here));
      return;
    }
    if (!isDirectory(entry)) return;
    const reader = entry.createReader();
    for (;;) {
      const batch = await batchOf(reader);
      if (batch === undefined) {
        unreadable += 1;
        return;
      }
      if (batch.length === 0) return;
      for (const child of batch) await walk(child, here, depth + 1);
    }
  };
  for (const root of roots) await walk(root, '', 0);
  return { found: files, unreadable };
}
