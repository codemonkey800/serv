import { fireEvent, render, screen } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../api/types';
import { entry } from '../browser/testutil';
import { dismissToast, toastItems } from '../lib/toast';
import { Checksum } from './checksum';
import type { PopHandle } from '../lib/dismiss';

const DIGEST = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';
const OTHER = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855';

const tick = () => new Promise((r) => setTimeout(r, 0));
const settle = async () => {
  for (let i = 0; i < 4; i++) {
    await tick();
    flush();
  }
};

const file = (name = 'a.bin', over: Partial<Entry> = {}) => entry('/d/', name, 'other', { size: 10, mtime: 5, ...over });

function stub(handler: (url: string, init?: RequestInit) => Response | Promise<Response>) {
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => handler(String(input), init));
  vi.stubGlobal('fetch', fn);
  return fn;
}
const ok = (d = DIGEST) => new Response(d, { status: 200 });

/** The popover with a button to open it, as the viewer's `⋯` menu does. */
function Opened(props: { entry: Entry }) {
  let pop: PopHandle | undefined;
  return (
    <>
      <button aria-label="Checksum" onClick={(e) => pop?.toggle(e.currentTarget)} />
      <Checksum entry={props.entry} handle={(h) => (pop = h)} />
    </>
  );
}

beforeEach(() => {
  for (const t of toastItems()) dismissToast(t.id);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('Checksum', () => {
  it('fetches nothing until the button is clicked', async () => {
    const fn = stub(() => ok());
    render(() => <Opened entry={file()} />);
    await settle();
    expect(fn).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('shows the loading text, then the digest, after one request', async () => {
    let release: (r: Response) => void = () => {};
    const fn = stub(() => new Promise<Response>((r) => (release = r)));
    render(() => <Opened entry={file()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    flush();
    expect(screen.getByRole('dialog', { name: 'SHA-256 checksum' })).toHaveTextContent('Computing…');
    expect(screen.getByText(/Computing/)).toHaveAttribute('aria-busy', 'true');
    release(ok());
    await settle();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(DIGEST);
    expect(fn).toHaveBeenCalledTimes(1);
    expect(String(fn.mock.calls[0][0])).toBe('/d/a.bin?hash');
  });

  it('copies the digest and toasts', async () => {
    const writeText = vi.fn(async () => {});
    stub(() => ok());
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    render(() => <Opened entry={file()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    await settle();
    fireEvent.click(screen.getByText('Copy'));
    await settle();
    expect(writeText).toHaveBeenCalledWith(DIGEST);
    expect(toastItems().map((t) => t.message)).toContain('Checksum copied');
  });

  it('shows an error, and Try again fetches again', async () => {
    let n = 0;
    const fn = stub(() =>
      ++n === 1
        ? new Response(JSON.stringify({ error: { code: 'internal', message: 'boom' } }), {
            status: 500,
            headers: { 'Content-Type': 'application/json' },
          })
        : ok(),
    );
    render(() => <Opened entry={file()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    await settle();
    expect(screen.getByRole('dialog')).toHaveTextContent("Couldn't compute the checksum.");
    fireEvent.click(screen.getByText('Try again'));
    await settle();
    expect(fn).toHaveBeenCalledTimes(2);
    expect(screen.getByLabelText('SHA-256')).toHaveValue(DIGEST);
  });

  it('does not fetch again when the popover is closed and reopened', async () => {
    const fn = stub(() => ok());
    render(() => <Opened entry={file()} />);
    const btn = screen.getByLabelText('Checksum');
    fireEvent.click(btn);
    await settle();
    fireEvent.click(btn);
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.click(btn);
    flush();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(DIGEST);
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('keeps a pending request running when the popover closes', async () => {
    let signal: AbortSignal | null | undefined;
    let release: (r: Response) => void = () => {};
    const fn = stub((_u, init) => {
      signal = init?.signal;
      return new Promise<Response>((r) => (release = r));
    });
    render(() => <Opened entry={file()} />);
    const btn = screen.getByLabelText('Checksum');
    fireEvent.click(btn);
    flush();
    fireEvent.click(btn);
    flush();
    expect(signal?.aborted).toBe(false);
    fireEvent.click(btn);
    flush();
    expect(fn).toHaveBeenCalledTimes(1);
    release(ok());
    await settle();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(DIGEST);
  });

  it('closes and aborts the pending request when the entry changes to another file', async () => {
    let signal: AbortSignal | null | undefined;
    const fn = stub((u, init) => {
      signal = init?.signal;
      return new Promise<Response>(() => {});
    });
    const [e, setE] = createSignal(file('a.bin'));
    render(() => <Opened entry={e()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    flush();
    expect(signal?.aborted).toBe(false);
    setE(file('b.bin'));
    flush();
    expect(signal?.aborted).toBe(true);
    expect(screen.queryByRole('dialog')).toBeNull();
    // The new file hashes on its own first open.
    stub(() => ok(OTHER));
    fireEvent.click(screen.getByLabelText('Checksum'));
    await settle();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(OTHER);
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('keeps the popover and request when the entry is replaced by one for the same path', async () => {
    let signal: AbortSignal | null | undefined;
    let release: (r: Response) => void = () => {};
    const fn = stub((_u, init) => {
      signal = init?.signal;
      return new Promise<Response>((r) => (release = r));
    });
    const [e, setE] = createSignal(file('a.bin', { size: 0, mtime: 0 }));
    render(() => <Opened entry={e()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    flush();
    // The folder listing lands: the same file, now with its real size and mtime.
    setE(file('a.bin', { size: 999, mtime: 77 }));
    flush();
    expect(signal?.aborted).toBe(false);
    expect(screen.getByRole('dialog')).toHaveTextContent('Computing…');
    release(ok());
    await settle();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(DIGEST);
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('asks the server again after a remount instead of reusing an old digest', async () => {
    let answer = DIGEST;
    const fn = stub(() => ok(answer));
    const first = render(() => <Opened entry={file()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    await settle();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(DIGEST);
    first.unmount();
    answer = OTHER;
    render(() => <Opened entry={file()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    await settle();
    expect(screen.getByLabelText('SHA-256')).toHaveValue(OTHER);
    expect(fn).toHaveBeenCalledTimes(2);
  });

  it('closes when the window loses focus, such as a press inside an iframe', async () => {
    stub(() => ok());
    render(() => <Opened entry={file()} />);
    fireEvent.click(screen.getByLabelText('Checksum'));
    await settle();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    fireEvent.blur(window);
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('closes on Escape without letting the key reach the viewer, and on an outside press', async () => {
    stub(() => ok());
    const seen = vi.fn();
    window.addEventListener('keydown', seen);
    render(() => <Opened entry={file()} />);
    const btn = screen.getByLabelText('Checksum');
    fireEvent.click(btn);
    await settle();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    flush();
    expect(seen).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(btn);
    fireEvent.click(btn);
    flush();
    fireEvent.pointerDown(document.body);
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
    window.removeEventListener('keydown', seen);
  });
});
