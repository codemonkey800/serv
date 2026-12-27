import { getOwner, onCleanup } from 'solid-js';

export type Scope = 'global' | 'browser' | 'viewer' | 'dialog';

export interface ShortcutOptions {
  scope?: Scope;
  /** Fire even while focus is in an input, textarea or contenteditable. Default false. */
  inInput?: boolean;
}

interface Reg {
  spec: Spec;
  handler: (e: KeyboardEvent) => void;
  inInput: boolean;
}
interface Spec {
  key: string;
  ctrl: boolean;
  meta: boolean;
  alt: boolean;
  shift: boolean;
  mod: boolean;
}

const regs: Record<Scope, Reg[]> = { global: [], browser: [], viewer: [], dialog: [] };

/** Parses `a`, `ArrowLeft`, `shift+?`, `ctrl+k` or `mod+k` (ctrl or meta). */
export function parseKey(spec: string): Spec {
  const parts = spec.length > 1 ? spec.split('+') : [spec];
  const raw = parts.pop() || '+';
  const mods = new Set(parts.map((p) => p.toLowerCase()));
  return {
    key: raw.length === 1 ? raw.toLowerCase() : raw,
    ctrl: mods.has('ctrl'),
    meta: mods.has('meta'),
    alt: mods.has('alt'),
    shift: mods.has('shift'),
    mod: mods.has('mod'),
  };
}

function matches(s: Spec, e: KeyboardEvent): boolean {
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  if (k !== s.key) return false;
  if (s.mod) {
    if (!(e.ctrlKey || e.metaKey)) return false;
  } else if (e.ctrlKey !== s.ctrl || e.metaKey !== s.meta) return false;
  if (e.altKey !== s.alt) return false;
  // Shift is part of a printable character like `?`, so only letters and named keys check it.
  const printable = e.key.length === 1 && e.key.toLowerCase() === e.key.toUpperCase();
  return printable || e.shiftKey === s.shift;
}

export function isEditable(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  return t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement || t.isContentEditable;
}

/** True where `mod` is `⌘`, which shortcut hints spell differently. */
export const isMac = () => /Mac|iPhone|iPad/.test(navigator.platform);

const ACTIVATABLE = 'a[href], button, [role=button], [role^=menuitem], summary, select';

/**
 * Enter and Space activate a focused control natively, so shortcuts must not take them.
 * Links inside a listbox option (the browser's row and tile names) are excluded: they take
 * focus on click, and the listbox's own Enter shortcut must open the selected entry.
 */
function activatesControl(e: KeyboardEvent): boolean {
  if (e.key !== 'Enter' && e.key !== ' ') return false;
  const t = e.target;
  return t instanceof Element && t.closest(ACTIVATABLE) !== null && t.closest('[role=option]') === null;
}

/** Scopes that can receive a key now. A dialog is modal; a viewer covers the browser. */
function activeScopes(): Scope[] {
  if (regs.dialog.length) return ['dialog'];
  if (regs.viewer.length) return ['viewer', 'global'];
  return ['browser', 'global'];
}

function onKeyDown(e: KeyboardEvent) {
  if (e.isComposing || activatesControl(e)) return;
  const editing = isEditable(e.target);
  for (const scope of activeScopes()) {
    // The most recently registered handler for a key wins within a scope.
    for (let i = regs[scope].length - 1; i >= 0; i--) {
      const r = regs[scope][i];
      if (!matches(r.spec, e) || (editing && !r.inInput)) continue;
      e.preventDefault();
      r.handler(e);
      return;
    }
  }
}

let installed = false;
function sync() {
  const any = Object.values(regs).some((l) => l.length);
  if (any && !installed) window.addEventListener('keydown', onKeyDown);
  else if (!any && installed) window.removeEventListener('keydown', onKeyDown);
  installed = any;
}

/**
 * Registers a shortcut until the calling owner is disposed (or the returned function runs).
 * Resolution: an open `dialog` scope gets every key; otherwise `viewer` (when mounted), then
 * `browser`, then `global`. A scope that has no binding for the key lets it fall through.
 */
export function useShortcut(
  key: string,
  handler: (e: KeyboardEvent) => void,
  opts: ShortcutOptions = {},
): () => void {
  const reg: Reg = { spec: parseKey(key), handler, inInput: !!opts.inInput };
  const list = regs[opts.scope ?? 'global'];
  list.push(reg);
  sync();
  const off = () => {
    const i = list.indexOf(reg);
    if (i >= 0) list.splice(i, 1);
    sync();
  };
  if (getOwner()) onCleanup(off);
  return off;
}
