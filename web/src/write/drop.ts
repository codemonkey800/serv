// Turns a drop or a file picker selection into files with their relative upload names.

/** One file to upload and its `/`-separated name relative to the target folder. */
export interface PickedFile {
  file: File;
  name: string;
}

// The subset of the File and Directory Entries API a drop gives us.
interface FsEntry {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
}
interface FsFileEntry extends FsEntry {
  file(ok: (f: File) => void, err?: (e: unknown) => void): void;
}
interface FsDirEntry extends FsEntry {
  createReader(): { readEntries(ok: (list: FsEntry[]) => void, err?: (e: unknown) => void): void };
}

const isDirEntry = (e: FsEntry): e is FsDirEntry => e.isDirectory;
const isFileEntry = (e: FsEntry): e is FsFileEntry => e.isFile;

/** Every child of a folder entry. `readEntries` returns batches until an empty one. */
async function readAll(dir: FsDirEntry): Promise<FsEntry[]> {
  const reader = dir.createReader();
  const out: FsEntry[] = [];
  for (;;) {
    const batch = await new Promise<FsEntry[]>((ok, err) => reader.readEntries(ok, err));
    if (!batch.length) return out;
    out.push(...batch);
  }
}

/** Walks an entry, adding files with their path below the drop. Unreadable entries are skipped. */
export async function walkEntry(entry: FsEntry, prefix: string, out: PickedFile[]): Promise<void> {
  const name = prefix + entry.name;
  if (isFileEntry(entry)) {
    try {
      const file = await new Promise<File>((ok, err) => entry.file(ok, err));
      out.push({ file, name });
    } catch {
      // Permission or race with deletion: skip it.
    }
  } else if (isDirEntry(entry)) {
    let kids: FsEntry[] = [];
    try {
      kids = await readAll(entry);
    } catch {
      return;
    }
    for (const k of kids) await walkEntry(k, name + '/', out);
  }
}

/**
 * Files in a drop, recursing into dropped folders. The entries must be taken synchronously in
 * the drop handler, before the DataTransfer is cleared, so call this from inside it.
 */
export function filesFromDrop(dt: DataTransfer): Promise<PickedFile[]> {
  const items = dt.items ? [...dt.items].filter((i) => i.kind === 'file') : [];
  const entries = items.map((i) => (typeof i.webkitGetAsEntry === 'function' ? i.webkitGetAsEntry() : null));
  if (!items.length || entries.some((e) => !e)) {
    // No entries API: plain files only, flat.
    return Promise.resolve([...(dt.files ?? [])].map((file) => ({ file, name: file.name })));
  }
  return (async () => {
    const out: PickedFile[] = [];
    for (const e of entries) await walkEntry(e as unknown as FsEntry, '', out);
    return out;
  })();
}

/** Files from an `<input type=file>`, keeping a picked folder's structure when the browser gives it. */
export function filesFromInput(list: FileList | null): PickedFile[] {
  return [...(list ?? [])].map((file) => ({ file, name: file.webkitRelativePath || file.name }));
}
