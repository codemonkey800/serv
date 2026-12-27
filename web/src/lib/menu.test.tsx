import { fireEvent, render, screen } from '@solidjs/testing-library';
import { Show } from '@solidjs/web';
import { createSignal, flush } from 'solid-js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useShortcut } from './keys';
import { Menu, type MenuAnchor, type MenuItem } from './menu';
import { useSheet } from './touch';

const CHOICES = [
  { id: 'zip', label: 'Zip', hint: '.zip' },
  { id: 'tar', label: 'Tar', hint: '.tar' },
];
const ITEMS: MenuItem[] = [
  { id: 'open', label: 'Open', icon: 'folder', kbd: '↵', group: 'open' },
  { id: 'download', label: 'Download as…', icon: 'download', group: 'get', choices: CHOICES },
  // Shares the list, as two submenus may.
  { id: 'command', label: 'Copy command', icon: 'terminal', group: 'get', choices: CHOICES },
  { id: 'details', label: 'Details', icon: 'info', group: 'get' },
  { id: 'delete', label: 'Delete', icon: 'trash', kbd: 'Del', group: 'delete', danger: true },
];

const tick = async (ms = 0) => {
  await new Promise((r) => setTimeout(r, ms));
  flush();
};
/** One animation frame, after which the menu listens for scrolls. */
const frame = async () => {
  await new Promise((r) => requestAnimationFrame(r));
  flush();
};

afterEach(() => {
  // jsdom schedules animation frames with setTimeout: one left on the fake clock would stall them all.
  if (vi.isFakeTimers()) vi.runOnlyPendingTimers();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** Renders an opener button, focuses it and opens the menu from it. */
async function open(opts: { sheet?: boolean; anchor?: MenuAnchor; items?: MenuItem[] } = {}) {
  const calls: unknown[][] = [];
  const [shown, setShown] = createSignal(false);
  const onClose = vi.fn(() => {
    calls.push(['close']);
    setShown(false);
  });
  const onPick = vi.fn((item: MenuItem, choice?: string) => {
    calls.push(['pick', item.id, choice, document.activeElement?.textContent]);
  });
  render(() => (
    <>
      <button>Opener</button>
      <Show when={shown()}>
        <Menu
          label="Actions for a.txt"
          title="a.txt"
          items={opts.items ?? ITEMS}
          anchor={opts.anchor ?? { x: 20, y: 30 }}
          sheet={opts.sheet ?? false}
          onPick={onPick}
          onClose={onClose}
        />
      </Show>
    </>
  ));
  const opener = screen.getByRole('button', { name: 'Opener' });
  opener.focus();
  setShown(true);
  flush();
  await tick();
  return { opener, onClose, onPick, calls };
}

const menu = () => screen.queryByRole('menu', { name: 'Actions for a.txt' });
const item = (id: string) => document.querySelector<HTMLButtonElement>(`[data-action="${id}"]`)!;
const choice = (id: string) => document.querySelector<HTMLButtonElement>(`[data-choice="${id}"]`)!;
const submenu = () => document.querySelector<HTMLElement>('.cmenu.sub');
const focused = () => document.activeElement as HTMLElement;
/** A key on whatever has focus; false when the menu prevented its default. */
const key = (k: string, init: KeyboardEventInit = {}) => {
  const allowed = fireEvent.keyDown(focused(), { key: k, ...init });
  flush();
  return allowed;
};

describe('Menu', () => {
  it('has its roles and labels, hints and parent attributes', async () => {
    await open();
    expect(menu()).toBeInTheDocument();
    expect(screen.getAllByRole('menuitem')).toHaveLength(5);
    expect(item('open').querySelector('small')).toHaveTextContent('↵');
    expect(item('open').querySelector('svg')).not.toBeNull();
    expect(item('download')).toHaveAttribute('aria-haspopup', 'menu');
    expect(item('download')).toHaveAttribute('aria-expanded', 'false');
    expect(item('open')).not.toHaveAttribute('aria-haspopup');
    expect(item('delete')).toHaveClass('dng');
    expect(item('open')).not.toHaveClass('dng');
    expect(document.querySelector('.sheet-h')).toBeNull();
  });

  it('draws separators only between groups', async () => {
    await open();
    const order = [...menu()!.children].map((c) => (c.classList.contains('msep') ? '-' : (c as HTMLElement).dataset.action));
    expect(order).toEqual(['open', '-', 'download', 'command', 'details', '-', 'delete']);
  });

  it('mounts in .app when there is one', async () => {
    const app = document.body.appendChild(document.createElement('div'));
    app.className = 'app';
    await open();
    expect(app.contains(menu())).toBe(true);
    app.remove();
  });

  it('places itself from its measured size, at a point or by a button', async () => {
    const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect');
    rect.mockReturnValue({ left: 0, top: 0, right: 200, bottom: 300, width: 200, height: 300 } as DOMRect);
    await open({ anchor: { x: 100, y: window.innerHeight - 10 } });
    expect(menu()!.style.left).toBe('100px');
    expect(menu()!.style.top).toBe(`${window.innerHeight - 310}px`);
    expect(menu()!.style.visibility).toBe('');
  });

  it('hangs below a button it is anchored to', async () => {
    const button = document.createElement('button');
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return (
        this === button
          ? { left: 500, top: 100, right: 540, bottom: 130, width: 40, height: 30 }
          : { left: 0, top: 0, right: 200, bottom: 300, width: 200, height: 300 }
      ) as DOMRect;
    });
    await open({ anchor: { el: button } });
    expect(menu()!.style.left).toBe('340px');
    expect(menu()!.style.top).toBe('130px');
  });

  it('focuses the first item, and arrows, Home and End move and wrap', async () => {
    await open();
    expect(focused()).toBe(item('open'));
    expect(key('ArrowUp')).toBe(false);
    expect(focused()).toBe(item('delete'));
    key('ArrowDown');
    expect(focused()).toBe(item('open'));
    key('ArrowDown');
    expect(focused()).toBe(item('download'));
    key('End');
    expect(focused()).toBe(item('delete'));
    key('Home');
    expect(focused()).toBe(item('open'));
  });

  it('jumps to the next item starting with a letter, and cycles', async () => {
    await open();
    key('d');
    expect(focused()).toBe(item('download'));
    key('D', { shiftKey: true });
    expect(focused()).toBe(item('details'));
    key('d');
    expect(focused()).toBe(item('delete'));
    key('d');
    expect(focused()).toBe(item('download'));
    key('z');
    expect(focused()).toBe(item('download'));
    key('o', { ctrlKey: true });
    expect(focused()).toBe(item('download'));
  });

  it('opens a submenu with → and closes it with ←', async () => {
    await open();
    key('ArrowDown');
    key('ArrowRight');
    expect(submenu()).toHaveAttribute('aria-label', 'Download as…');
    expect(submenu()).toHaveAttribute('role', 'menu');
    expect(item('download')).toHaveAttribute('aria-expanded', 'true');
    expect(focused()).toBe(choice('zip'));
    key('ArrowDown');
    expect(focused()).toBe(choice('tar'));
    key('ArrowDown');
    expect(focused()).toBe(choice('zip'));
    key('t');
    expect(focused()).toBe(choice('tar'));
    key('ArrowLeft');
    expect(submenu()).toBeNull();
    expect(focused()).toBe(item('download'));
    expect(item('download')).toHaveAttribute('aria-expanded', 'false');
  });

  it('closes the submenu on the first Escape and the menu on the second, back to the opener', async () => {
    const { opener, onClose } = await open();
    key('ArrowDown');
    key('ArrowRight');
    key('Escape');
    expect(submenu()).toBeNull();
    expect(focused()).toBe(item('download'));
    expect(onClose).not.toHaveBeenCalled();
    expect(key('Escape')).toBe(false);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(menu()).toBeNull();
    expect(focused()).toBe(opener);
  });

  it('closes on Tab, back to the opener', async () => {
    const { opener, onClose } = await open();
    expect(key('Tab')).toBe(false);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(focused()).toBe(opener);
  });

  it('calls onClose then onPick on a click, with focus already back', async () => {
    const { calls } = await open();
    fireEvent.click(item('details'));
    flush();
    expect(calls).toEqual([['close'], ['pick', 'details', undefined, 'Opener']]);
  });

  it('leaves Enter and Space to the focused button', async () => {
    const { calls, onPick } = await open();
    const behind = vi.fn();
    window.addEventListener('keydown', behind);
    expect(key('Enter')).toBe(true);
    expect(key(' ')).toBe(true);
    expect(behind).not.toHaveBeenCalled();
    expect(onPick).not.toHaveBeenCalled();
    // What a browser does with that default.
    fireEvent.click(focused());
    flush();
    expect(calls).toEqual([['close'], ['pick', 'open', undefined, 'Opener']]);
    window.removeEventListener('keydown', behind);
  });

  it('passes a choice id with the parent it was opened from', async () => {
    const { calls } = await open();
    fireEvent.click(item('download'));
    flush();
    expect(focused()).toBe(choice('zip'));
    // Over to the other parent: the same choices, another owner.
    fireEvent.click(item('command'));
    flush();
    expect(document.querySelectorAll('.cmenu.sub')).toHaveLength(1);
    fireEvent.click(choice('tar'));
    flush();
    expect(calls).toEqual([['close'], ['pick', 'command', 'tar', 'Opener']]);
  });

  it('places a submenu beside its item', async () => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return (
        this.dataset.action
          ? { left: 100, top: 80, right: 320, bottom: 116, width: 220, height: 36 }
          : { left: 0, top: 0, right: 180, bottom: 90, width: 180, height: 90 }
      ) as DOMRect;
    });
    await open();
    fireEvent.click(item('download'));
    flush();
    expect(submenu()!.style.left).toBe('320px');
    expect(submenu()!.style.top).toBe('80px');
    expect(submenu()!.style.visibility).toBe('');
  });

  it('opens a submenu after the pointer rests, and closes it after it rests elsewhere', async () => {
    await open();
    vi.useFakeTimers();
    const rest = (ms: number) => {
      vi.advanceTimersByTime(ms);
      flush();
    };
    fireEvent.pointerEnter(item('download'));
    rest(100);
    fireEvent.pointerLeave(item('download'));
    rest(100);
    expect(submenu()).toBeNull();

    fireEvent.pointerEnter(item('download'));
    rest(150);
    expect(submenu()).not.toBeNull();
    // Hovering doesn't take focus.
    expect(focused()).toBe(item('open'));

    // Crossing another item on the way into the submenu keeps it.
    fireEvent.pointerEnter(item('details'));
    rest(100);
    fireEvent.pointerEnter(submenu()!);
    rest(200);
    expect(submenu()).not.toBeNull();

    fireEvent.pointerEnter(item('command'));
    rest(150);
    expect(submenu()).toHaveAttribute('aria-label', 'Copy command');

    fireEvent.pointerEnter(item('details'));
    rest(150);
    expect(submenu()).toBeNull();
  });

  it('closes a hovered submenu when the arrows move off its item', async () => {
    await open();
    fireEvent.click(item('download'));
    flush();
    item('download').focus();
    key('ArrowDown');
    expect(submenu()).toBeNull();
    expect(focused()).toBe(item('command'));
  });

  it('lets no key through to a shortcut behind it', async () => {
    const j = vi.fn();
    const off = useShortcut('j', j, { scope: 'browser' });
    await open();
    key('j');
    expect(j).not.toHaveBeenCalled();
    key('Escape');
    fireEvent.keyDown(focused(), { key: 'j' });
    expect(j).toHaveBeenCalledTimes(1);
    off();
  });

  it('closes on a press outside, not inside', async () => {
    const { opener, onClose } = await open();
    fireEvent.pointerDown(item('open'));
    fireEvent.click(item('download'));
    flush();
    fireEvent.pointerDown(choice('zip'));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.pointerDown(opener);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it.each([
    ['the window losing focus', () => fireEvent.blur(window)],
    ['a resize', () => fireEvent(window, new Event('resize'))],
    ['a wheel outside', () => fireEvent.wheel(document.body)],
    ['a scroll outside', () => fireEvent.scroll(document.body)],
  ])('closes on %s', async (_, dismiss) => {
    const { onClose } = await open();
    await frame();
    dismiss();
    flush();
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(menu()).toBeNull();
  });

  it('stays open through its own scroll, and a scroll reported as it opens', async () => {
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => frames.push(cb));
    const { onClose } = await open();
    // Before the first frame: from something that scrolled before the menu opened.
    fireEvent.scroll(document.body);
    for (const cb of frames.splice(0)) cb(0);
    fireEvent.scroll(menu()!);
    fireEvent.wheel(item('open'));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.scroll(document.body);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('stops listening once closed', async () => {
    const { onClose, opener } = await open();
    await frame();
    key('Escape');
    fireEvent.pointerDown(opener);
    fireEvent.blur(window);
    fireEvent.scroll(document.body);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe('Menu as a sheet', () => {
  it('has the title, choices hints and no shortcut hints, and is not measured', async () => {
    await open({ sheet: true });
    expect(menu()).toHaveClass('sheet');
    expect(menu()!.querySelector('.sheet-h')).toHaveTextContent('a.txt');
    expect(menu()!.parentElement).toHaveClass('sheet-scrim');
    expect(menu()!.querySelector('small')).toBeNull();
    expect(menu()!.getAttribute('style')).toBeNull();
    expect(focused()).toBe(item('open'));
  });

  it('expands a parent row inline, one at a time', async () => {
    const { calls } = await open({ sheet: true });
    fireEvent.click(item('download'));
    flush();
    expect(submenu()).toBeNull();
    expect(item('download')).toHaveAttribute('aria-expanded', 'true');
    expect(menu()!.contains(choice('zip'))).toBe(true);
    expect(choice('zip')).toHaveClass('mi', 'sub');
    expect(choice('zip').querySelector('small')).toHaveTextContent('.zip');
    fireEvent.click(item('download'));
    flush();
    expect(choice('zip')).toBeNull();
    fireEvent.click(item('download'));
    fireEvent.click(item('command'));
    flush();
    expect(document.querySelectorAll('[data-choice="zip"]')).toHaveLength(1);
    fireEvent.click(choice('zip'));
    flush();
    expect(calls).toEqual([['close'], ['pick', 'command', 'zip', 'Opener']]);
  });

  it('takes the same keys inline', async () => {
    const { onClose } = await open({ sheet: true });
    key('ArrowDown');
    key('ArrowRight');
    expect(focused()).toBe(choice('zip'));
    key('ArrowDown');
    key('ArrowDown');
    expect(focused()).toBe(item('command'));
    expect(choice('zip')).not.toBeNull();
    key('ArrowLeft');
    expect(choice('zip')).toBeNull();
    expect(focused()).toBe(item('download'));
    key('ArrowRight');
    key('Escape');
    expect(choice('zip')).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    key('Escape');
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('closes on a press on the scrim, and not on a click whose press was elsewhere', async () => {
    const { onClose, opener } = await open({ sheet: true });
    const scrim = document.querySelector('.sheet-scrim')!;
    // The finger of a long press lifting over the sheet that opened under it.
    fireEvent.click(scrim);
    fireEvent.pointerDown(item('open'));
    fireEvent.click(scrim);
    fireEvent.pointerDown(scrim);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(scrim);
    flush();
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(focused()).toBe(opener);
  });

  it('stays open through a resize', async () => {
    const { onClose } = await open({ sheet: true });
    fireEvent(window, new Event('resize'));
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe('useSheet', () => {
  const app = (width: number) => {
    const el = document.body.appendChild(document.createElement('div'));
    el.className = 'app';
    vi.spyOn(el, 'clientWidth', 'get').mockReturnValue(width);
    return el;
  };

  it('is true in an app 640px wide or less', () => {
    const el = app(640);
    expect(useSheet()).toBe(true);
    el.remove();
    const wide = app(641);
    expect(useSheet()).toBe(false);
    wide.remove();
    expect(useSheet()).toBe(false);
  });

  it('is true for a finger, however wide', () => {
    vi.stubGlobal('matchMedia', (q: string) => ({ matches: q === '(pointer: coarse)' }));
    expect(useSheet()).toBe(true);
  });
});
