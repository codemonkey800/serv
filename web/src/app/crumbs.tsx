import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, onSettled } from 'solid-js';
import { useDismiss } from '../lib/dismiss';
import { Icon } from '../lib/icons';
import { browseUrl, viewUrl } from './router';

export interface Crumb {
  name: string;
  /** Where the crumb links: a folder, or the viewed file for the last one in view mode. */
  href: string;
}

/** Folders from the root to `p`. When `p` is a file, the file itself is the last one. */
export function crumbs(p: string): Crumb[] {
  const segs = p.split('/').filter(Boolean);
  const isFile = !p.endsWith('/');
  return segs.map((name, i) => {
    const full = '/' + segs.slice(0, i + 1).join('/');
    const last = isFile && i === segs.length - 1;
    return { name, href: last ? viewUrl(full) : browseUrl(full) };
  });
}

/**
 * How many leading folders to fold into `…` so the rest fits in `room`. `lead` always shows, `dots`
 * shows once anything is folded, and the last item is never folded: it shrinks instead.
 */
export function foldCount(room: number, lead: number, dots: number, items: readonly number[]): number {
  let rest = items.reduce((a, b) => a + b, 0);
  if (lead + rest <= room) return 0;
  for (let n = 1; n < items.length; n++) {
    rest -= items[n - 1];
    if (lead + dots + rest <= room) return n;
  }
  return Math.max(0, items.length - 1);
}

/**
 * The fold count for a one-line path, kept current as the path, the width and the fonts change.
 * `ghost` is an invisible copy at natural width whose children are the lead, the dots and the items.
 */
export function useFold(items: () => readonly unknown[], box: () => HTMLElement | undefined, ghost: () => HTMLElement | undefined) {
  const [folded, setFolded] = createSignal(0, { ownedWrite: true });
  const measure = () => {
    const room = box()?.clientWidth;
    const g = ghost();
    // No width: the row is hidden at this size.
    if (!room || !g) return;
    const [lead = 0, dots = 0, ...rest] = Array.from(g.children, (e) => e.getBoundingClientRect().width);
    setFolded(foldCount(room, lead, dots, rest));
  };
  createEffect(items, () => measure());
  let ro: ResizeObserver | undefined;
  onSettled(() => {
    if (typeof ResizeObserver === 'undefined') return;
    ro = new ResizeObserver(measure);
    for (const el of [box(), ghost()]) if (el) ro.observe(el);
  });
  onCleanup(() => ro?.disconnect());
  // A shorter path can render before it is measured, so never fold its last item.
  return () => Math.max(0, Math.min(folded(), items().length - 1));
}

/** The `…` standing in for folded folders: a button that lists them as links. */
function Folded(props: { items: Crumb[] }) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  let root: HTMLSpanElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  useDismiss(open, () => root, close);
  return (
    <span class="pop crumb-fold" ref={root}>
      <button
        ref={trigger}
        class="crumb"
        aria-haspopup="menu"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label="Show hidden folders"
        title="Show hidden folders"
        onClick={() => setOpen(!open())}
      >
        …
      </button>
      <Show when={open()}>
        <div class="menu" role="menu" aria-label="Hidden folders">
          <For each={props.items}>
            {(c) => (
              <a class="mi" role="menuitem" href={c.href} title={c.name} onClick={() => close()}>
                <Icon name="folder" />
                <span class="mi-n">{c.name}</span>
              </a>
            )}
          </For>
        </div>
      </Show>
    </span>
  );
}

/**
 * A path on one line, as links. When there is no room the folders nearest the root fold into `…`,
 * so the last one always shows, shortened if it has to be.
 */
export function Breadcrumbs(props: {
  items: Crumb[];
  /** Show the link to the root. */
  home: boolean;
  /** The last item is the page being shown, not a folder above it. */
  current?: boolean;
  class?: string;
}) {
  // Once per change: `isLast` compares the crumbs themselves.
  const items = createMemo(() => props.items);
  let box: HTMLElement | undefined;
  let ghost: HTMLSpanElement | undefined;
  const folded = useFold(
    items,
    () => box,
    () => ghost,
  );
  const cur = (last: boolean) => 'crumb' + (last ? ' last' : '') + (last && props.current ? ' cur' : '');
  const isLast = (c: Crumb) => c === items()[items().length - 1];
  return (
    <nav class={'crumbs' + (props.class ? ' ' + props.class : '')} aria-label="Breadcrumb" ref={(el) => (box = el)}>
      <Show when={props.home}>
        <a
          class="crumb"
          href={browseUrl('/')}
          aria-label="Root"
          aria-current={props.current && !items().length ? 'page' : undefined}
        >
          <Icon name="home" />
        </a>
      </Show>
      <Show when={folded() > 0}>
        <Show when={props.home}>
          <Icon name="chr" />
        </Show>
        <Folded items={items().slice(0, folded())} />
      </Show>
      <For each={items().slice(folded())}>
        {(c, i) => (
          <>
            <Show when={props.home || folded() > 0 || i() > 0}>
              <Icon name="chr" />
            </Show>
            <a
              href={c.href}
              class={cur(isLast(c))}
              title={c.name}
              aria-current={props.current && isLast(c) ? 'page' : undefined}
            >
              {c.name}
            </a>
          </>
        )}
      </For>
      {/* The names are drawn by CSS from data-n, so nothing here is text on the page. */}
      <span class="ghost" aria-hidden="true">
        <span ref={(el) => (ghost = el)}>
          <span>
            <Show when={props.home}>
              <span class="crumb">
                <Icon name="home" />
              </span>
            </Show>
          </span>
          <span>
            <Icon name="chr" />
            <span class="crumb" data-n="…" />
          </span>
          <For each={items()}>
            {(c) => (
              <span>
                <Icon name="chr" />
                <span class={cur(isLast(c))} data-n={c.name} />
              </span>
            )}
          </For>
        </span>
      </span>
    </nav>
  );
}
