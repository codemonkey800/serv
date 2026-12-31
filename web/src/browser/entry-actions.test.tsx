import { fireEvent, render, screen, within } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Browser } from '.';
import { info } from '../api/info';
import type { Entry, Info, Op } from '../api/types';
import { setPrefixForTest } from '../app/prefix';
import { dir } from '../app/router';
import { dismissToast, toastItems } from '../lib/toast';
import { openSave } from '../save';
import { dropEditRequest } from '../viewers/edit/mode';
import { entryActions, entryContext, folderActions, resetEntryActions, type FolderContext } from './entry';
import { registerBrowserActions } from './entry-actions';
import { closeEntryDialog } from './EntryDialogs';
import { picked } from './selection';
import {
  entry,
  fakeLayout,
  go,
  INFO,
  listing,
  resetAll,
  settle,
  stubSaveSupport,
  stubServer,
  type Routes,
} from './testutil';

vi.mock('../save', async (orig) => ({ ...(await orig<typeof import('../save')>()), openSave: vi.fn() }));

const D = '/d/';
const ALL: Op[] = ['read', 'upload', 'mkdir', 'rename', 'delete', 'edit'];

const file = entry(D, 'a b.txt', 'text', { size: 5, mtime: 1 });
const folder = entry(D, 'sub', 'directory');
const link = entry(D, 'link.txt', 'text', { size: 5, isSymlink: true, linkTarget: '/x.txt' });
const big = entry(D, 'big.log', 'text', { size: INFO.maxEdit + 1 });
const json = entry(D, 'data.json', 'json', { size: 2 });

let restoreLayout: () => void;
let clicked: string[];
let copied: string[];
let opened: Mock;

type Mock = ReturnType<typeof vi.fn<(...args: unknown[]) => Window | null>>;

beforeEach(() => {
  resetAll();
  closeEntryDialog();
  setPrefixForTest('');
  dropEditRequest();
  vi.mocked(openSave).mockReset();
  for (const t of toastItems()) dismissToast(t.id);
  restoreLayout = fakeLayout();
  go(D);
  clicked = [];
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    clicked.push(this.getAttribute('href')!);
  });
  copied = [];
  vi.stubGlobal('isSecureContext', true);
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText: vi.fn(async (t: string) => void copied.push(t)) } });
  opened = vi.fn();
  vi.stubGlobal('open', opened);
});
afterEach(() => {
  restoreLayout();
  setPrefixForTest(null);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const messages = () => toastItems().map((t) => t.message);

/** The actions of `e`, with the server's info loaded. */
async function actionsOf(e: Entry, can: Op[] = ['read'], over: Partial<Info> = {}) {
  stubServer({ info: { ...INFO, ...over } });
  await info();
  resetEntryActions();
  registerBrowserActions();
  flush();
  const ctx = entryContext({ dir: D, can }, e, 'browser');
  return { ctx, actions: entryActions(ctx) };
}

async function run(e: Entry, id: string, opts: { choice?: string; can?: Op[]; info?: Partial<Info> } = {}) {
  const { ctx, actions } = await actionsOf(e, opts.can, opts.info);
  const action = actions.find((a) => a.id === id)!;
  action.run(ctx, opts.choice);
  await settle(2);
  return ctx;
}

const READ_FILE = ['open', 'open-tab', 'open-raw', 'download', 'copy-command', 'copy-link', 'copy-path', 'share', 'checksum', 'details'];
const READ_FOLDER = ['open', 'open-tab', 'download-as', 'copy-command', 'copy-link', 'copy-path', 'share', 'details'];
const EDIT_FILE = ['open', 'open-tab', 'open-raw', 'edit', ...READ_FILE.slice(3)];

describe('which actions an entry has', () => {
  it.each([
    ['a file', file, ['read'], READ_FILE],
    ['a file, with every operation', file, ALL, EDIT_FILE],
    ['a folder', folder, ['read'], READ_FOLDER],
    ['a folder, with every operation', folder, ALL, READ_FOLDER],
    ['a symlink', link, ['read'], READ_FILE],
    ['a symlink, with every operation', link, ALL, READ_FILE],
    ['a text file over the editor limit', big, ALL, READ_FILE],
    ['a JSON file', json, ALL, READ_FILE],
    ['a code file', entry(D, 'a.rs', 'code'), ALL, EDIT_FILE],
    ['a Markdown file at the limit', entry(D, 'a.md', 'markdown', { size: INFO.maxEdit }), ALL, EDIT_FILE],
  ] as [string, Entry, Op[], string[]][])('%s', async (_name, e, can, ids) => {
    expect((await actionsOf(e, can)).actions.map((a) => a.id)).toEqual(ids);
  });

  it('has nothing without read', async () => {
    expect((await actionsOf(file, ['upload', 'edit'])).actions).toEqual([]);
  });

  it('has no Edit until the server has said how large a file it takes', () => {
    registerBrowserActions();
    flush();
    const ctx = entryContext({ dir: D, can: ALL }, file, 'browser');
    expect(entryActions(ctx).map((a) => a.id)).toEqual(READ_FILE);
  });

  it('asks which format or command only of a folder', async () => {
    const f = (await actionsOf(file)).actions;
    expect(f.filter((a) => a.choices)).toEqual([]);
    const d = (await actionsOf(folder)).actions;
    expect(d.filter((a) => a.choices).map((a) => [a.id, a.choices!.map((c) => c.id)])).toEqual([
      ['download-as', ['zip', 'tar', 'tar.gz']],
      ['copy-command', ['curl-zip', 'curl-tar', 'curl-tar.gz', 'wget']],
    ]);
  });
});

describe('Save to Photos on an entry', () => {
  const photo = entry(D, 'a b.jpg', 'image', { size: 7, mtime: 2 });
  const ids = async (e: Entry, can?: Op[]) => (await actionsOf(e, can)).actions.map((a) => a.id);

  it('is not there where the browser cannot share files', async () => {
    expect(await ids(photo)).toEqual(READ_FILE);
  });

  it('follows Download on a photo or a video', async () => {
    stubSaveSupport();
    const after = READ_FILE.indexOf('download') + 1;
    const expected = [...READ_FILE.slice(0, after), 'save-photos', ...READ_FILE.slice(after)];
    expect(await ids(photo)).toEqual(expected);
    expect(await ids(entry(D, 'CLIP.MOV', 'video'))).toEqual(expected);
    const action = (await actionsOf(photo)).actions[after];
    expect(action).toMatchObject({ label: 'Save to Photos', icon: 'savephoto', group: 'get' });
  });

  it.each([
    ['a text file', file, ['read']],
    ['a folder, whatever its name', entry(D, 'trip.jpg', 'directory'), ['read']],
    ['a video iOS cannot take', entry(D, 'a.mkv', 'video'), ['read']],
    ['a photo without read', photo, ['upload', 'edit']],
  ] as [string, Entry, Op[]][])('is not there on %s', async (_name, e, can) => {
    stubSaveSupport();
    expect(await ids(e, can)).not.toContain('save-photos');
  });

  it('opens the dialog on the raw file, with Download to fall back on', async () => {
    stubSaveSupport();
    await run(photo, 'save-photos');
    expect(openSave).toHaveBeenCalledExactlyOnceWith({
      items: [{ name: 'a b.jpg', url: '/d/a%20b.jpg', size: 7, mtime: 2 }],
      download: expect.any(Function),
    });
    expect(clicked).toEqual([]);
    vi.mocked(openSave).mock.calls[0][0].download();
    expect(clicked).toEqual(['/d/a%20b.jpg?download']);
  });

  it('keeps the path prefix in both URLs', async () => {
    stubSaveSupport();
    // The info is loaded first: the stubbed server answers only at the root.
    const { ctx, actions } = await actionsOf(photo);
    setPrefixForTest('/files');
    actions.find((a) => a.id === 'save-photos')!.run(ctx);
    const request = vi.mocked(openSave).mock.calls[0][0];
    expect(request.items[0].url).toBe('/files/d/a%20b.jpg');
    request.download();
    expect(clicked).toEqual(['/files/d/a%20b.jpg?download']);
  });
});

describe('what an entry action does', () => {
  it('opens a new tab on the viewer, the listing or the file itself', async () => {
    await run(file, 'open-tab');
    expect(opened).toHaveBeenLastCalledWith('/d/a%20b.txt?view', '_blank', 'noopener');
    await run(folder, 'open-tab');
    expect(opened).toHaveBeenLastCalledWith('/d/sub/', '_blank', 'noopener');
    await run(file, 'open-raw');
    expect(opened).toHaveBeenLastCalledWith('/d/a%20b.txt', '_blank', 'noopener');
  });

  it('opens the viewer to edit, without a mark in the URL', async () => {
    await run(file, 'edit', { can: ALL });
    expect(location.pathname + location.search).toBe('/d/a%20b.txt?view');
  });

  it('downloads a file, and a folder in the chosen format', async () => {
    await run(file, 'download');
    await run(folder, 'download-as', { choice: 'zip' });
    await run(folder, 'download-as', { choice: 'tar.gz' });
    expect(clicked).toEqual([
      '/d/a%20b.txt?download',
      '/__serv/download?path=/d/sub/',
      '/__serv/download?path=/d/sub/&format=tar.gz',
    ]);
  });

  it('copies one curl line for a file', async () => {
    await run(file, 'copy-command', { info: { auth: true } });
    expect(copied).toEqual([`curl -fL -u USER -o 'a b.txt' '${location.origin}/d/a%20b.txt'`]);
    expect(messages()).toContain('Command copied');
  });

  it("copies the chosen command for a folder", async () => {
    await run(folder, 'copy-command', { choice: 'curl-tar' });
    expect(copied).toEqual([
      `curl -fL -o 'sub.tar' '${location.origin}/__serv/download?path=/d/sub/&format=tar'`,
    ]);
  });

  it('copies an absolute, encoded link under the path prefix, and the plain path', async () => {
    // The info is loaded first: the stubbed server answers only at the root.
    await actionsOf(file);
    setPrefixForTest('/files');
    await run(file, 'copy-link');
    await run(folder, 'copy-link');
    await run(file, 'copy-path');
    await run(folder, 'copy-path');
    expect(copied).toEqual([
      `${location.origin}/files/d/a%20b.txt?view`,
      `${location.origin}/files/d/sub/`,
      '/d/a b.txt',
      '/d/sub/',
    ]);
    expect(messages()).toEqual(['Link copied', 'Link copied', 'Path copied', 'Path copied']);
  });

  it('says so when the clipboard refuses', async () => {
    vi.stubGlobal('isSecureContext', false);
    await run(file, 'copy-link');
    await run(file, 'copy-path');
    expect(messages()).toEqual(['Could not copy the link', 'Could not copy the path']);
    expect(toastItems().every((t) => t.kind === 'error')).toBe(true);
  });
});

async function mount(routes: Routes = {}) {
  stubServer({ lists: { [D]: listing(D, [folder, file]) }, ...routes });
  const r = render(() => <Browser />);
  await settle();
  return r;
}

const labels = () =>
  within(screen.getByRole('menu'))
    .getAllByRole('menuitem')
    .map((m) => m.querySelector('.mi-l')!.textContent);
const menuOf = (c: HTMLElement, p: string) => {
  fireEvent.click(c.querySelector(`[data-path="${p}"] .more`)!);
  flush();
};
const pick = async (name: string) => {
  fireEvent.click(screen.getByRole('menuitem', { name: new RegExp(`^${name}`) }));
  await settle(2);
};
const dialog = (name: string) => screen.getByRole('dialog', { name });

describe('the menu of a read-only share', () => {
  it('lists the read actions of a file and of a folder, in two groups', async () => {
    const { container } = await mount();
    menuOf(container, file.path);
    expect(labels()).toEqual([
      'Open',
      'Open in new tab',
      'Open raw file',
      'Download',
      'Copy download command',
      'Copy link',
      'Copy path',
      'Share…',
      'Checksum',
      'Details',
    ]);
    expect(screen.getAllByRole('separator')).toHaveLength(1);
    menuOf(container, folder.path);
    expect(labels()).toEqual([
      'Open',
      'Open in new tab',
      'Download as…',
      'Copy download command',
      'Copy link',
      'Copy path',
      'Share…',
      'Details',
    ]);
  });

  it.each([
    ['Share…', 'Share a b.txt'],
    ['Checksum', 'Checksum of a b.txt'],
    ['Details', 'Details of a b.txt'],
  ])('%s opens its dialog, and focus comes back to the button', async (item, name) => {
    const { container } = await mount();
    menuOf(container, file.path);
    await pick(item);
    expect(dialog(name)).toBeInTheDocument();
    fireEvent.click(within(dialog(name)).getByRole('button', { name: 'Close' }));
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(container.querySelector(`[data-path="${file.path}"] .more`));
  });
});

describe('the folder menu', () => {
  const open = (c: HTMLElement) => {
    fireEvent.contextMenu(c.querySelector('.scroll')!, { clientX: 5, clientY: 5 });
    flush();
  };

  it('acts on the browsed folder', async () => {
    const { container } = await mount();
    open(container);
    expect(labels()).toEqual(['Download as…', 'Copy download command', 'Copy link', 'Details', 'Refresh', 'Select all']);
    await pick('Copy link');
    expect(copied).toEqual([`${location.origin}/d/`]);

    open(container);
    await pick('Download as…');
    fireEvent.click(screen.getByRole('menuitem', { name: /^Tar/ }));
    expect(clicked).toEqual(['/__serv/download?path=/d/&format=tar']);

    open(container);
    await pick('Copy download command');
    fireEvent.click(screen.getByRole('menuitem', { name: /^curl\.zip/ }));
    await settle(2);
    expect(copied.at(-1)).toBe(`curl -fL -o 'd.zip' '${location.origin}/__serv/download?path=/d/'`);

    open(container);
    await pick('Details');
    const dlg = dialog('Details of d');
    expect(within(dlg).getByText('Folder')).toBeInTheDocument();
    expect(within(dlg).getByText('/d/')).toBeInTheDocument();
    expect(within(dlg).queryByText('Modified')).toBeNull();
    // Nothing was selected for it, and it stays where it was.
    expect(dir()).toBe(D);
    expect(picked().size).toBe(0);
  });

  it("names the served root by the server's name for it", async () => {
    stubServer({ info: { ...INFO, rootName: 'media' } });
    await info();
    registerBrowserActions();
    flush();
    const ctx: FolderContext = { dir: '/', can: ['read'], shown: [] };
    folderActions(ctx)
      .find((a) => a.id === 'copy-command')!
      .run(ctx, 'curl-zip');
    await settle(2);
    expect(copied).toEqual([`curl -fL -o 'media.zip' '${location.origin}/__serv/download?path=/'`]);
  });

  it('offers nothing about the folder without read', () => {
    registerBrowserActions();
    flush();
    expect(folderActions({ dir: D, can: ['upload'], shown: [] }).map((a) => a.id)).toEqual(['refresh']);
  });
});
