import { describe, expect, it } from 'vitest';
import { filesFromDrop, filesFromInput } from './drop';

// Fakes of the File and Directory Entries API.
const fileEntry = (name: string, body = name) => ({
  isFile: true,
  isDirectory: false,
  name,
  file: (ok: (f: File) => void) => setTimeout(() => ok(new File([body], name))),
});
/** A folder whose reader hands out children in batches of `batch`, like Chrome's 100. */
const dirEntry = (name: string, kids: unknown[], batch = 2) => ({
  isFile: false,
  isDirectory: true,
  name,
  createReader: () => {
    let at = 0;
    return {
      readEntries: (ok: (l: unknown[]) => void) =>
        setTimeout(() => {
          const out = kids.slice(at, at + batch);
          at += out.length;
          ok(out);
        }),
    };
  },
});
const brokenFile = (name: string) => ({
  isFile: true,
  isDirectory: false,
  name,
  file: (_ok: unknown, err: (e: unknown) => void) => setTimeout(() => err(new Error('gone'))),
});

function transfer(entries: unknown[], files: File[] = []): DataTransfer {
  const items = entries.map((e) => ({ kind: 'file', webkitGetAsEntry: () => e }));
  return { items, files, types: ['Files'] } as unknown as DataTransfer;
}

describe('filesFromDrop', () => {
  it('recurses into dropped folders and builds relative names', async () => {
    const dt = transfer([
      fileEntry('top.txt'),
      dirEntry('trip', [
        fileEntry('a.jpg'),
        fileEntry('b.jpg'),
        dirEntry('day 2', [fileEntry('c.mp4'), dirEntry('empty', [])]),
        fileEntry('d.md'),
      ]),
    ]);
    const out = await filesFromDrop(dt);
    expect(out.map((f) => f.name)).toEqual(['top.txt', 'trip/a.jpg', 'trip/b.jpg', 'trip/day 2/c.mp4', 'trip/d.md']);
    expect(out[0].file).toBeInstanceOf(File);
    expect(out[0].file.name).toBe('top.txt');
  });

  it('reads every batch of a large folder', async () => {
    const kids = Array.from({ length: 7 }, (_, i) => fileEntry(`f${i}`));
    const out = await filesFromDrop(transfer([dirEntry('big', kids, 3)]));
    expect(out).toHaveLength(7);
    expect(out[6].name).toBe('big/f6');
  });

  it('skips files it cannot read', async () => {
    const out = await filesFromDrop(transfer([dirEntry('d', [brokenFile('x'), fileEntry('y')])]));
    expect(out.map((f) => f.name)).toEqual(['d/y']);
  });

  it('falls back to flat files without the entries API', async () => {
    const f = new File(['x'], 'plain.txt');
    const dt = { items: [{ kind: 'file' }], files: [f], types: ['Files'] } as unknown as DataTransfer;
    expect(await filesFromDrop(dt)).toEqual([{ file: f, name: 'plain.txt' }]);
  });
});

describe('filesFromInput', () => {
  it('uses webkitRelativePath when a folder was picked', () => {
    const a = new File(['a'], 'a.txt');
    const b = new File(['b'], 'b.txt');
    Object.defineProperty(b, 'webkitRelativePath', { value: 'pics/b.txt' });
    const list = Object.assign([a, b], { item: (i: number) => [a, b][i] }) as unknown as FileList;
    expect(filesFromInput(list).map((f) => f.name)).toEqual(['a.txt', 'pics/b.txt']);
    expect(filesFromInput(null)).toEqual([]);
  });
});
