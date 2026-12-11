import { flush } from 'solid-js';
import { beforeEach, describe, expect, it } from 'vitest';
import {
  browserOrder,
  defaultSort,
  filterChips,
  filterEntries,
  kindLabel,
  orderEntries,
  parseSort,
  resetOrder,
  setDefaultSortForTest,
  setFilter,
  setSort,
  sortBy,
  sortEntries,
  type Sort,
} from './order';
import { entry } from './testutil';

const d = '/';
const files = [
  entry(d, 'img10.png', 'image', { size: 300, mtime: 3 }),
  entry(d, 'img2.png', 'image', { size: 100, mtime: 1 }),
  entry(d, 'Img1.png', 'image', { size: 200, mtime: 2 }),
  entry(d, 'b.mp3', 'audio', { size: 50, mtime: 9 }),
  entry(d, 'notes.md', 'markdown', { size: 400, mtime: 5 }),
  entry(d, 'z-dir', 'directory', { mtime: 1 }),
  entry(d, 'a-dir', 'directory', { mtime: 7 }),
];
const names = (es: { name: string }[]) => es.map((e) => e.name);
const sort = (key: Sort['key'], dir: Sort['dir'], foldersFirst = true): Sort => ({ key, dir, foldersFirst });

beforeEach(() => {
  localStorage.clear();
  setDefaultSortForTest(null);
  resetOrder();
  flush();
});

describe('sortEntries', () => {
  it('name: natural and case-insensitive, folders first', () => {
    expect(names(sortEntries(files, sort('name', 'asc')))).toEqual([
      'a-dir',
      'z-dir',
      'b.mp3',
      'Img1.png',
      'img2.png',
      'img10.png',
      'notes.md',
    ]);
    expect(names(sortEntries(files, sort('name', 'desc')))).toEqual([
      'z-dir',
      'a-dir',
      'notes.md',
      'img10.png',
      'img2.png',
      'Img1.png',
      'b.mp3',
    ]);
  });

  it('size: by bytes, ties in natural name order', () => {
    const tie = [...files, entry(d, 'img3.png', 'image', { size: 100 })];
    expect(names(sortEntries(tie, sort('size', 'desc')))).toEqual([
      'a-dir',
      'z-dir',
      'notes.md',
      'img10.png',
      'Img1.png',
      'img2.png',
      'img3.png',
      'b.mp3',
    ]);
    expect(names(sortEntries(files, sort('size', 'asc'))).slice(2)).toEqual([
      'b.mp3',
      'img2.png',
      'Img1.png',
      'img10.png',
      'notes.md',
    ]);
  });

  it('modified: newest or oldest first, folders still first', () => {
    expect(names(sortEntries(files, sort('mtime', 'desc')))).toEqual([
      'a-dir',
      'z-dir',
      'b.mp3',
      'notes.md',
      'img10.png',
      'Img1.png',
      'img2.png',
    ]);
    expect(names(sortEntries(files, sort('mtime', 'asc'))).slice(0, 3)).toEqual(['z-dir', 'a-dir', 'img2.png']);
  });

  it('kind: by kind label (Markdown, MP3 audio, PNG image), then natural name', () => {
    expect(names(sortEntries(files, sort('kind', 'asc'))).slice(2)).toEqual([
      'notes.md',
      'b.mp3',
      'Img1.png',
      'img2.png',
      'img10.png',
    ]);
    expect(names(sortEntries(files, sort('kind', 'desc'))).slice(2)).toEqual([
      'Img1.png',
      'img2.png',
      'img10.png',
      'b.mp3',
      'notes.md',
    ]);
  });

  it('can mix folders in when foldersFirst is off', () => {
    expect(names(sortEntries(files, sort('name', 'asc', false)))).toEqual([
      'a-dir',
      'b.mp3',
      'Img1.png',
      'img2.png',
      'img10.png',
      'notes.md',
      'z-dir',
    ]);
  });
});

describe('filters', () => {
  it('derives chips from the kinds present, in a fixed order', () => {
    expect(filterChips(files)).toEqual([
      { id: 'all', label: 'All', count: 7 },
      { id: 'folders', label: 'Folders', count: 2 },
      { id: 'images', label: 'Images', count: 3 },
      { id: 'audio', label: 'Audio', count: 1 },
      { id: 'documents', label: 'Documents', count: 1 },
    ]);
  });

  it('filters by group', () => {
    expect(names(filterEntries(files, 'images'))).toEqual(['img10.png', 'img2.png', 'Img1.png']);
    expect(filterEntries(files, 'all')).toHaveLength(7);
  });

  it('orderEntries applies the current browserOrder', () => {
    setFilter('images');
    setSort(sort('size', 'asc'));
    flush();
    expect(browserOrder()).toEqual({ filter: 'images', sort: sort('size', 'asc') });
    expect(names(orderEntries(files))).toEqual(['img2.png', 'Img1.png', 'img10.png']);
  });
});

describe('persistence', () => {
  it('saves the sort to serv:sort and reads it back', () => {
    sortBy('size');
    flush();
    expect(JSON.parse(localStorage.getItem('serv:sort')!)).toEqual(sort('size', 'desc'));
    sortBy('size');
    flush();
    expect(browserOrder().sort.dir).toBe('asc');
    resetOrder();
    flush();
    expect(browserOrder().sort).toEqual(sort('size', 'asc'));
  });

  it('ignores a malformed saved sort', () => {
    expect(parseSort('nope')).toEqual(sort('name', 'asc'));
    expect(parseSort('{"key":"bogus"}')).toEqual(sort('name', 'asc'));
    expect(parseSort('{"key":"mtime","dir":"desc","foldersFirst":false}')).toEqual(sort('mtime', 'desc', false));
  });
});

describe('server default sort', () => {
  it('reads each key and order from the meta tag, date meaning mtime', () => {
    const keys = { name: 'name', size: 'size', date: 'mtime', kind: 'kind' } as const;
    for (const [word, key] of Object.entries(keys)) {
      for (const dir of ['asc', 'desc'] as const) {
        setDefaultSortForTest(`${word} ${dir}`);
        expect(defaultSort()).toEqual(sort(key, dir));
      }
    }
  });

  it('is name ascending without a tag or with a malformed one', () => {
    expect(defaultSort()).toEqual(sort('name', 'asc'));
    for (const bad of ['', 'date', 'date up', 'mtime desc', 'date desc x', 'constructor asc', 'date  desc']) {
      setDefaultSortForTest(bad);
      expect(defaultSort()).toEqual(sort('name', 'asc'));
    }
  });

  it('starts the browser in the server order when nothing is saved', () => {
    setDefaultSortForTest('date desc');
    resetOrder();
    flush();
    expect(browserOrder().sort).toEqual(sort('mtime', 'desc'));
    expect(localStorage.getItem('serv:sort')).toBeNull();
  });

  it('lets a saved sort win', () => {
    setDefaultSortForTest('date desc');
    localStorage.setItem('serv:sort', JSON.stringify(sort('size', 'asc')));
    resetOrder();
    flush();
    expect(browserOrder().sort).toEqual(sort('size', 'asc'));
  });

  it('saves a pick, which then survives a reset', () => {
    setDefaultSortForTest('date desc');
    resetOrder();
    flush();
    sortBy('name');
    flush();
    expect(JSON.parse(localStorage.getItem('serv:sort')!)).toEqual(sort('name', 'asc'));
    resetOrder();
    flush();
    expect(browserOrder().sort).toEqual(sort('name', 'asc'));
  });

  it('falls back to the server default for a malformed saved sort', () => {
    setDefaultSortForTest('size asc');
    expect(parseSort('nope')).toEqual(sort('size', 'asc'));
    localStorage.setItem('serv:sort', '{"key":"bogus"}');
    resetOrder();
    flush();
    expect(browserOrder().sort).toEqual(sort('size', 'asc'));
  });
});

describe('kindLabel', () => {
  it('names the type like the mockup', () => {
    expect(kindLabel(entry(d, 'a.jpg', 'image'))).toBe('JPEG image');
    expect(kindLabel(entry(d, 'a.mp3', 'audio'))).toBe('MP3 audio');
    expect(kindLabel(entry(d, 'a.pdf', 'pdf'))).toBe('PDF document');
    expect(kindLabel(entry(d, 'x', 'directory'))).toBe('Folder');
    expect(kindLabel(entry(d, 'Makefile', 'other'))).toBe('File');
  });
});
