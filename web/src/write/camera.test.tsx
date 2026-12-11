import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry, Op } from '../api/types';
import { Browser } from '../browser';
import { entry, fakeLayout, go, INFO, listing, resetAll, settle, stubServer } from '../browser/testutil';
import { ToastHost } from '../lib/toast';
import { WriteLayer } from '.';
import type { SendRequest, Transfer } from './uploads';

const D = '/d/';
let restoreLayout: () => void;
beforeEach(() => {
  resetAll();
  restoreLayout = fakeLayout();
});
afterEach(() => {
  restoreLayout();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const touch = () =>
  vi.stubGlobal('matchMedia', (q: string) => ({
    matches: q === '(pointer: coarse)',
    addEventListener() {},
    removeEventListener() {},
  }));

/** A manual upload sender, so tests control each request. */
function sender() {
  const calls: { req: SendRequest; reply: (s: number, b?: unknown) => void }[] = [];
  const send = vi.fn((req: SendRequest): Transfer => {
    let ok!: (r: { status: number; body: string }) => void;
    const done = new Promise<{ status: number; body: string }>((r) => (ok = r));
    calls.push({ req, reply: (s, b = {}) => ok({ status: s, body: JSON.stringify(b) }) });
    return { abort: () => ok({ status: -1, body: '' }), done };
  });
  return { send, calls };
}

async function mount(can: Op[] = ['read', 'upload', 'mkdir', 'rename', 'delete']) {
  const entries: Entry[] = [entry(D, 'a.txt', 'text', { size: 10 })];
  stubServer({ info: { ...INFO, writable: true }, lists: { [D]: listing(D, entries, can) } });
  const { send, calls } = sender();
  go(D);
  const r = render(() => (
    <div class="app">
      <Browser />
      <WriteLayer send={send} />
      <ToastHost />
    </div>
  ));
  await settle();
  const picker = r.container.querySelector<HTMLInputElement>('[data-upload-input]');
  const camera = r.container.querySelector<HTMLInputElement>('[data-camera-input]');
  return { ...r, calls, picker, camera };
}

const bar = (c: HTMLElement) => c.querySelector<HTMLButtonElement>('.pop button.btn.pri')!;
const fab = (c: HTMLElement) => c.querySelector<HTMLButtonElement>('button.fab')!;
const item = (name: string) => screen.getByRole('menuitem', { name });
const choose = (input: HTMLInputElement, f: File) => {
  Object.defineProperty(input, 'files', { value: [f], configurable: true });
  fireEvent.change(input);
  flush();
};

describe('camera upload', () => {
  it('on a desktop, Upload opens the picker directly', async () => {
    const { container, picker } = await mount();
    const click = vi.spyOn(picker!, 'click');
    const b = bar(container);
    expect(b).toHaveAccessibleName('Upload');
    fireEvent.click(b);
    flush();
    expect(click).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('menu')).toBeNull();
    expect(b).not.toHaveAttribute('aria-haspopup');
    expect(b).not.toHaveAttribute('aria-expanded');
  });

  it('on touch, Upload opens a menu with every choice', async () => {
    touch();
    const { container, picker } = await mount();
    const click = vi.spyOn(picker!, 'click');
    const b = bar(container);
    expect(b).toHaveAttribute('aria-haspopup', 'menu');
    expect(b).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(b);
    flush();
    const menu = screen.getByRole('menu', { name: 'Upload' });
    expect([...menu.querySelectorAll('[role=menuitem]')].map((i) => i.textContent)).toEqual([
      'Choose files',
      'Take photo',
      'Record video',
      'New paste',
    ]);
    expect(b).toHaveAttribute('aria-expanded', 'true');
    expect(click).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(item('Choose files'));
  });

  it('Choose files clicks the picker and closes the menu', async () => {
    touch();
    const { container, picker, camera } = await mount();
    const click = vi.spyOn(picker!, 'click');
    const other = vi.spyOn(camera!, 'click');
    fireEvent.click(bar(container));
    flush();
    fireEvent.click(item('Choose files'));
    flush();
    expect(click).toHaveBeenCalledTimes(1);
    expect(other).not.toHaveBeenCalled();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('Take photo opens the camera input for images and closes the menu', async () => {
    touch();
    const { container, picker, camera } = await mount();
    const click = vi.spyOn(camera!, 'click');
    const other = vi.spyOn(picker!, 'click');
    fireEvent.click(bar(container));
    flush();
    fireEvent.click(item('Take photo'));
    flush();
    expect(camera).toHaveAttribute('accept', 'image/*');
    expect(click).toHaveBeenCalledTimes(1);
    expect(other).not.toHaveBeenCalled();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('Record video opens the camera input for video and closes the menu', async () => {
    touch();
    const { container, camera } = await mount();
    const click = vi.spyOn(camera!, 'click');
    fireEvent.click(bar(container));
    flush();
    fireEvent.click(item('Record video'));
    flush();
    expect(camera).toHaveAttribute('accept', 'video/*');
    expect(click).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('menu')).toBeNull();
    // Back to photo: the accept value follows the entry chosen last.
    fireEvent.click(bar(container));
    flush();
    fireEvent.click(item('Take photo'));
    flush();
    expect(camera).toHaveAttribute('accept', 'image/*');
  });

  it('the camera input captures a single file and accepts one media type', async () => {
    const { camera } = await mount();
    expect(camera).not.toBeNull();
    expect(camera).toHaveAttribute('accept', 'image/*');
    expect(camera!.hasAttribute('capture')).toBe(true);
    expect(camera!.hasAttribute('multiple')).toBe(false);
    expect(camera!.hidden).toBe(true);
  });

  it('a capture is queued keeping both on a name clash', async () => {
    const { camera, calls } = await mount();
    choose(camera!, new File(['x'], 'image.jpg', { type: 'image/jpeg' }));
    expect(calls).toHaveLength(1);
    expect(calls[0].req).toMatchObject({ dir: D, name: 'image.jpg', onConflict: 'rename' });
    calls[0].reply(200, entry(D, 'image (1).jpg', 'image'));
    await settle();
    expect(screen.getByRole('region', { name: 'Uploads' })).toHaveTextContent('image (1).jpg');
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('the picker still sends onConflict=fail', async () => {
    const { picker, calls } = await mount();
    choose(picker!, new File(['x'], 'n.txt'));
    expect(calls[0].req).toMatchObject({ name: 'n.txt', onConflict: 'fail' });
  });

  it('Escape, an outside press and the trigger close the menu', async () => {
    touch();
    const { container } = await mount();
    const b = bar(container);
    fireEvent.click(b);
    flush();
    expect(screen.getByRole('menu')).toBeTruthy();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(document.activeElement).toBe(b);

    fireEvent.click(b);
    flush();
    fireEvent.pointerDown(document.body);
    flush();
    expect(screen.queryByRole('menu')).toBeNull();

    fireEvent.click(b);
    flush();
    expect(screen.getByRole('menu')).toBeTruthy();
    fireEvent.pointerDown(b);
    fireEvent.click(b);
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('changing folder closes the menu', async () => {
    touch();
    const { container } = await mount();
    fireEvent.click(bar(container));
    flush();
    expect(screen.getByRole('menu')).toBeTruthy();
    go('/d/sub/');
    await settle();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('without upload permission there is no button and no camera input', async () => {
    touch();
    const { container, camera, picker } = await mount(['read', 'mkdir']);
    expect(screen.queryByRole('button', { name: 'Upload' })).toBeNull();
    expect(container.querySelector('button.fab')).toBeNull();
    expect(camera).toBeNull();
    expect(picker).toBeNull();
  });

  it('the FAB opens the same menu', async () => {
    touch();
    const { container } = await mount();
    const f = fab(container);
    expect(f).toHaveAccessibleName('Upload');
    fireEvent.click(f);
    flush();
    const menu = screen.getByRole('menu', { name: 'Upload' });
    expect(menu.closest('.upfab')).not.toBeNull();
    expect(menu.querySelectorAll('[role=menuitem]')).toHaveLength(4);
    expect(f).toHaveAttribute('aria-expanded', 'true');
  });
});
