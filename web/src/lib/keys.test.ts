import { createRoot } from 'solid-js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useShortcut, type Scope } from './keys';

const offs: Array<() => void> = [];
function reg(key: string, scope: Scope, fn = vi.fn(), inInput = false) {
  offs.push(useShortcut(key, fn, { scope, inInput }));
  return fn;
}
function press(key: string, init: KeyboardEventInit = {}, target: EventTarget = document.body) {
  const ev = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(ev);
  return ev;
}
afterEach(() => {
  offs.splice(0).forEach((o) => o());
  document.body.innerHTML = '';
});

describe('useShortcut', () => {
  it('fires a global shortcut and prevents the default', () => {
    const fn = reg('/', 'global');
    const ev = press('/');
    expect(fn).toHaveBeenCalledTimes(1);
    expect(ev.defaultPrevented).toBe(true);
  });

  it('does nothing for other keys', () => {
    const fn = reg('/', 'global');
    const ev = press('x');
    expect(fn).not.toHaveBeenCalled();
    expect(ev.defaultPrevented).toBe(false);
  });

  it('matches modifiers exactly, and mod means ctrl or meta', () => {
    const plain = reg('k', 'global');
    const mod = reg('mod+k', 'global');
    press('k', { ctrlKey: true });
    expect(mod).toHaveBeenCalledTimes(1);
    press('k', { metaKey: true });
    expect(mod).toHaveBeenCalledTimes(2);
    expect(plain).not.toHaveBeenCalled();
    press('k');
    expect(plain).toHaveBeenCalledTimes(1);
  });

  it('matches a shifted printable key like ?', () => {
    const fn = reg('?', 'global');
    press('?', { shiftKey: true });
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('matches named keys', () => {
    const fn = reg('ArrowRight', 'viewer');
    press('ArrowRight');
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('the top-most active scope wins: dialog > viewer > browser > global', () => {
    const g = reg('Escape', 'global');
    const b = reg('Escape', 'browser');
    press('Escape');
    expect([g.mock.calls.length, b.mock.calls.length]).toEqual([0, 1]);

    const v = reg('Escape', 'viewer');
    press('Escape');
    expect([g.mock.calls.length, b.mock.calls.length, v.mock.calls.length]).toEqual([0, 1, 1]);

    const d = reg('Escape', 'dialog');
    press('Escape');
    expect([g.mock.calls.length, b.mock.calls.length, v.mock.calls.length, d.mock.calls.length]).toEqual([
      0, 1, 1, 1,
    ]);
  });

  it('a scope without a binding lets global keys through, except under a dialog', () => {
    const g = reg('/', 'global');
    reg('j', 'browser');
    press('/');
    expect(g).toHaveBeenCalledTimes(1);
    reg('x', 'viewer');
    press('/');
    expect(g).toHaveBeenCalledTimes(2);
    reg('Escape', 'dialog');
    press('/');
    expect(g).toHaveBeenCalledTimes(2); // the dialog is modal
  });

  it('a viewer hides browser shortcuts', () => {
    const b = reg('ArrowRight', 'browser');
    const v = reg('ArrowRight', 'viewer');
    press('ArrowRight');
    expect(b).not.toHaveBeenCalled();
    expect(v).toHaveBeenCalledTimes(1);
  });

  it('releases the shortcut when its scope is disposed, so lower scopes work again', () => {
    const b = reg('Escape', 'browser');
    createRoot((dispose) => {
      useShortcut('Escape', vi.fn(), { scope: 'dialog' });
      press('Escape');
      expect(b).not.toHaveBeenCalled();
      dispose();
    });
    press('Escape');
    expect(b).toHaveBeenCalledTimes(1);
  });

  it('the latest registration wins within a scope', () => {
    const a = reg('x', 'browser');
    const b = reg('x', 'browser');
    press('x');
    expect([a.mock.calls.length, b.mock.calls.length]).toEqual([0, 1]);
  });

  it('is ignored while focus is in an input, textarea or contenteditable', () => {
    const fn = reg('/', 'global');
    const input = document.createElement('input');
    const ta = document.createElement('textarea');
    const ce = document.createElement('div');
    ce.setAttribute('contenteditable', 'true');
    // jsdom does not implement isContentEditable
    Object.defineProperty(ce, 'isContentEditable', { value: true });
    document.body.append(input, ta, ce);
    for (const el of [input, ta, ce]) {
      const ev = press('/', {}, el);
      expect(ev.defaultPrevented).toBe(false);
    }
    expect(fn).not.toHaveBeenCalled();
    press('/', {}, document.body);
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('inInput opts a shortcut into inputs', () => {
    const fn = reg('Escape', 'dialog', vi.fn(), true);
    const input = document.createElement('input');
    document.body.append(input);
    press('Escape', {}, input);
    expect(fn).toHaveBeenCalledTimes(1);
  });
  it('lets Enter and Space activate a focused button, link or menu item', () => {
    const fn = reg('Enter', 'browser');
    const sp = reg(' ', 'browser');
    const btn = document.createElement('button');
    const click = vi.fn();
    btn.addEventListener('click', click);
    const a = document.createElement('a');
    a.href = '/a/';
    const span = document.createElement('span');
    a.append(span);
    const mi = document.createElement('div');
    mi.setAttribute('role', 'menuitemradio');
    const rb = document.createElement('div');
    rb.setAttribute('role', 'button');
    const summary = document.createElement('summary');
    document.body.append(btn, a, mi, rb, summary);
    for (const el of [btn, span, mi, rb, summary]) {
      expect(press('Enter', {}, el).defaultPrevented).toBe(false);
      expect(press(' ', {}, el).defaultPrevented).toBe(false);
    }
    expect(fn).not.toHaveBeenCalled();
    expect(sp).not.toHaveBeenCalled();

    // A real keyboard Enter on a focused button clicks it unless the keydown is cancelled.
    btn.focus();
    const ev = press('Enter', {}, btn);
    if (!ev.defaultPrevented) btn.click();
    expect(click).toHaveBeenCalledTimes(1);

    // Elsewhere, and for other keys on a button, shortcuts still fire.
    press('Enter');
    expect(fn).toHaveBeenCalledTimes(1);
    const j = reg('j', 'browser');
    press('j', {}, btn);
    expect(j).toHaveBeenCalledTimes(1);
  });

  it('gives Enter to the shortcut when a focused link sits inside a listbox option', () => {
    const fn = reg('Enter', 'browser');
    const opt = document.createElement('div');
    opt.setAttribute('role', 'option');
    const a = document.createElement('a');
    a.href = '/a.txt?view';
    a.tabIndex = -1;
    opt.append(a);
    document.body.append(opt);
    expect(press('Enter', {}, a).defaultPrevented).toBe(true);
    expect(fn).toHaveBeenCalledTimes(1);
  });
});
