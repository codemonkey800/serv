import { fireEvent, render, screen, within } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry, MetaResponse, SizeResponse } from '../api/types';
import { setPrefixForTest } from '../app/prefix';
import { formatSize } from '../lib/format';
import { dismissToast, toastItems } from '../lib/toast';
import { closeEntryDialog, EntryDialogs, formatDuration, openEntryDialog, type EntryDialogRequest } from './EntryDialogs';
import { sizes } from './sizes';
import { entry, go, press, resetAll, settle } from './testutil';

const D = '/d/';
const DIGEST = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';

interface Pending {
  path: string;
  signal: AbortSignal | null | undefined;
  answer: (body: unknown, status?: number) => void;
}

let requests: Record<'size' | 'meta', Pending[]>;
let copied: string[];

beforeEach(() => {
  resetAll();
  setPrefixForTest('');
  for (const t of toastItems()) dismissToast(t.id);
  go(D);
  requests = { size: [], meta: [] };
  vi.stubGlobal(
    'fetch',
    vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const u = new URL(String(input), 'http://x');
      if (u.search === '?hash') return Promise.resolve(new Response(DIGEST));
      const route = u.pathname.endsWith('/size') ? 'size' : u.pathname.endsWith('/meta') ? 'meta' : null;
      if (!route) return Promise.resolve(new Response('', { status: 404 }));
      return new Promise<Response>((resolve) => {
        requests[route].push({
          path: u.searchParams.get('path')!,
          signal: init?.signal,
          answer: (body, status = 200) =>
            resolve(new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })),
        });
      });
    }),
  );
  copied = [];
  vi.stubGlobal('isSecureContext', true);
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText: vi.fn(async (t: string) => void copied.push(t)) } });
});
afterEach(() => {
  closeEntryDialog();
  setPrefixForTest(null);
  vi.unstubAllGlobals();
});

async function open(e: Entry, type: EntryDialogRequest['type'] = 'details') {
  const r = render(() => (
    <>
      <button>opener</button>
      <EntryDialogs />
    </>
  ));
  screen.getByText('opener').focus();
  openEntryDialog({ type, entry: e });
  await settle(2);
  return r;
}

/** The details, as `label: value` in order. */
const rows = () =>
  [...document.querySelectorAll('.edlg-dl dt')].map((dt) => `${dt.textContent}: ${dt.nextElementSibling!.textContent}`);
const row = (label: string) =>
  [...document.querySelectorAll('.edlg-dl dt')].find((dt) => dt.textContent === label)?.nextElementSibling;
const shut = () => {
  fireEvent.click(screen.getByRole('button', { name: 'Close' }));
  flush();
};

const MTIME = new Date(2024, 0, 2, 3, 4, 5).getTime();
const modified = () => expect.stringMatching(/^Modified: .+ \(.+\)$/);

describe('Details', () => {
  it('shows a file, and copies its path', async () => {
    await open(entry(D, 'a b.txt', 'text', { size: 2048, mtime: MTIME }));
    expect(screen.getByRole('dialog', { name: 'Details of a b.txt' })).toHaveAttribute('aria-modal', 'true');
    expect(screen.getByRole('heading', { name: 'a b.txt' })).toBeInTheDocument();
    expect(rows()).toEqual([
      'Name: a b.txt',
      'Path: /d/a b.txt',
      'Type: Plain text',
      `Size: ${formatSize(2048)} (${(2048).toLocaleString()} bytes)`,
      modified(),
    ]);
    fireEvent.click(screen.getByRole('button', { name: 'Copy path' }));
    await settle(2);
    expect(copied).toEqual(['/d/a b.txt']);
    expect(toastItems().map((t) => t.message)).toEqual(['Path copied']);
    expect(requests.size).toEqual([]);
    expect(requests.meta).toEqual([]);
  });

  const folder = entry(D, 'sub', 'directory', { mtime: MTIME });
  const answer = async (body: SizeResponse | object, status?: number) => {
    requests.size[0].answer(body, status);
    await settle();
  };

  it("asks a folder's size on open, and shows it with the file count", async () => {
    await open(folder);
    expect(requests.size.map((r) => r.path)).toEqual(['/d/sub/']);
    expect(within(row('Size') as HTMLElement).getByRole('img', { name: 'Calculating size' })).toBeInTheDocument();
    expect(row('Contains')).toBeUndefined();
    await answer({ bytes: 4096, files: 1, partial: false });
    expect(row('Size')).toHaveTextContent(formatSize(4096));
    expect(row('Contains')).toHaveTextContent(/^1 file$/);
  });

  it('marks a partial walk on both', async () => {
    await open(folder);
    await answer({ bytes: 4096, files: 12, partial: true });
    expect(row('Size')).toHaveTextContent(`≥ ${formatSize(4096)}`);
    expect(row('Contains')).toHaveTextContent('≥ 12 files');
  });

  it('shows a dash when the walk fails', async () => {
    await open(folder);
    await answer({ error: 'internal', message: 'boom' }, 500);
    expect(row('Size')).toHaveTextContent('—');
    expect(row('Contains')).toBeUndefined();
  });

  it('uses a size the list already has', async () => {
    const release = sizes.want(folder.path);
    await settle(1);
    await answer({ bytes: 10, files: 2, partial: false });
    await open(folder);
    expect(row('Contains')).toHaveTextContent('2 files');
    expect(requests.size).toHaveLength(1);
    release();
  });

  it('releases the size request on close', async () => {
    await open(folder);
    expect(requests.size[0].signal?.aborted).toBe(false);
    shut();
    expect(requests.size[0].signal?.aborted).toBe(true);
  });

  it("shows a symlink's target", async () => {
    await open(entry(D, 'l', 'text', { isSymlink: true, linkTarget: '/real/file.txt' }));
    expect(row('Link to')).toHaveTextContent('/real/file.txt');
    expect(row('Modified')).toBeUndefined();
  });

  it('says so when the target is withheld', async () => {
    await open(entry(D, 'l', 'text', { isSymlink: true }));
    expect(row('Link to')).toHaveTextContent("a location serv doesn't show");
  });

  const image = entry(D, 'p.jpg', 'image', { size: 9 });
  const video = entry(D, 'v.mp4', 'video', { size: 9 });
  const meta = async (body: MetaResponse | object, status?: number) => {
    requests.meta[0].answer(body, status);
    await settle();
  };

  it("adds an image's dimensions once they are known", async () => {
    await open(image);
    expect(requests.meta.map((r) => r.path)).toEqual(['/d/p.jpg']);
    expect(row('Dimensions')).toBeUndefined();
    await meta({ width: 4032, height: 3024 });
    expect(row('Dimensions')).toHaveTextContent('4032 × 3024');
    expect(row('Duration')).toBeUndefined();
  });

  it("adds a video's dimensions and duration", async () => {
    await open(video);
    await meta({ video: { codec: 'h264', width: 1920, height: 1080, durationMs: 3_723_000 } });
    expect(row('Dimensions')).toHaveTextContent('1920 × 1080');
    expect(row('Duration')).toHaveTextContent('1:02:03');
  });

  it('leaves them out when the server has none, or fails', async () => {
    await open(video);
    await meta({});
    expect(rows().join()).not.toMatch(/Dimensions|Duration/);
    shut();
    openEntryDialog({ type: 'details', entry: video });
    await settle(2);
    requests.meta[1].answer({ error: 'internal', message: 'boom' }, 500);
    await settle();
    expect(rows().join()).not.toMatch(/Dimensions|Duration/);
    expect(toastItems()).toEqual([]);
  });

  it('aborts the meta request on close', async () => {
    await open(image);
    expect(requests.meta[0].signal?.aborted).toBe(false);
    shut();
    expect(requests.meta[0].signal?.aborted).toBe(true);
  });

  it('formats a duration', () => {
    expect([999, 61_000, 600_000, 3_600_000].map(formatDuration)).toEqual(['0:01', '1:01', '10:00', '1:00:00']);
  });
});

describe('Checksum', () => {
  it('computes on open and copies', async () => {
    await open(entry(D, 'a.bin', 'other', { size: 3 }), 'checksum');
    expect(screen.getByRole('dialog', { name: 'Checksum of a.bin' })).toBeInTheDocument();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(DIGEST);
    fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
    await settle(2);
    expect(copied).toEqual([DIGEST]);
    expect(toastItems().map((t) => t.message)).toEqual(['Checksum copied']);
  });
});

describe('Share', () => {
  it.each([
    ['a file', entry(D, 'a b.txt'), '/d/a%20b.txt?view', 'Share this file'],
    ['a folder', entry(D, 'sub', 'directory'), '/d/sub/', 'Share this folder'],
  ])("shows the link to %s, not the page's address", async (_name, e, path, heading) => {
    setPrefixForTest('/files');
    const href = `${location.origin}/files${path}`;
    await open(e, 'share');
    expect(href).not.toBe(location.href);
    expect(screen.getByRole('heading', { name: heading })).toBeInTheDocument();
    expect(screen.getByLabelText('Link')).toHaveValue(href);
    expect(screen.getByRole('img', { name: 'QR code for this link' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
    await settle(2);
    expect(copied).toEqual([href]);
  });
});

describe('the dialog', () => {
  it('closes on Escape or a press outside it, and gives focus back', async () => {
    await open(entry(D, 'a.txt'));
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Close' }));
    press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(screen.getByText('opener'));
    openEntryDialog({ type: 'details', entry: entry(D, 'a.txt') });
    await settle(2);
    fireEvent.mouseDown(document.querySelector('.scrim')!);
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(screen.getByText('opener'));
  });

  it('closes when the folder changes', async () => {
    await open(entry(D, 'a.txt'));
    go('/other/');
    await settle(2);
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});
