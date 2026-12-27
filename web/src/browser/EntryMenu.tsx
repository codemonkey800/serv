// The one menu of the browser: an entry's actions, a selection's batch actions or the folder's, built
// when it opens. Also the `⋯` button that opens it on a row or tile.
import { Show } from '@solidjs/web';
import { createEffect, onCleanup, untrack } from 'solid-js';
import type { Entry } from '../api/types';
import { dir, mode } from '../app/router';
import { Icon } from '../lib/icons';
import { Menu, type MenuAnchor, type MenuItem } from '../lib/menu';
import { batchActions } from './batch';
import { entryActions, entryContext, folderActions } from './entry';
import { browserHandle, type BrowserHandle } from './hooks';
import { closeMenu, menuRequest, type MenuRequest, type MenuTarget } from './menu';

interface Built {
  label: string;
  items: MenuItem[];
  run: (id: string, choice?: string) => void;
}

/** An action is a menu row already, so the rows are the actions, run with the context captured now. */
function bind<C>(label: string, ctx: C, actions: (MenuItem & { run: (ctx: C, choice?: string) => void })[]): Built {
  return { label, items: actions, run: (id, choice) => actions.find((a) => a.id === id)?.run(ctx, choice) };
}

function build(target: MenuTarget, h: BrowserHandle): Built {
  const browsed = { dir: h.dir(), can: h.can() };
  if (target.kind === 'folder') {
    const ctx = { ...browsed, shown: h.shown() };
    return bind('Actions for this folder', ctx, folderActions(ctx));
  }
  const { entry, where } = target;
  const selection = h.selection();
  // One of several selected entries: the menu acts on them all.
  if (where === 'browser' && selection.length > 1 && selection.some((e) => e.path === entry.path)) {
    const ctx = { ...browsed, entries: selection };
    const actions = batchActions(ctx).map((a) => ({ ...a, group: a.danger ? 'delete' : 'batch' }));
    return bind(`Actions for ${selection.length.toLocaleString()} items`, ctx, actions);
  }
  const ctx = entryContext(target.unlisted ? { ...browsed, can: ['read'] } : browsed, entry, where);
  return bind(`Actions for ${entry.name}`, ctx, entryActions(ctx));
}

function RequestMenu(props: { request: MenuRequest; handle: BrowserHandle }) {
  const { request, built } = untrack(() => ({ request: props.request, built: build(props.request.target, props.handle) }));
  // Nothing to offer: nothing opens.
  if (!built.items.length) {
    closeMenu();
    return null;
  }
  return (
    <Menu
      label={built.label}
      title={built.label}
      items={built.items}
      anchor={request.anchor}
      onPick={(item, choice) => {
        request.onPick?.(item);
        built.run(item.id, choice);
      }}
      onClose={closeMenu}
    />
  );
}

/** Rendered once, by the browser. Closed by a change of folder or mode. */
export function MenuHost() {
  createEffect(
    () => `${mode()}\n${dir()}`,
    (_, prev) => {
      if (prev !== undefined) closeMenu();
    },
  );
  onCleanup(closeMenu);
  return (
    // Keyed: a menu reads its anchor once, so each request mounts its own.
    <Show when={browserHandle() && menuRequest()} keyed>
      {(request) => <RequestMenu request={request} handle={untrack(browserHandle)!} />}
    </Show>
  );
}

/** A row's or tile's `⋯`. Pressing it while its menu is open closes the menu. */
export function MoreButton(props: { entry: Entry; open: (anchor: MenuAnchor) => void }) {
  let button: HTMLButtonElement | undefined;
  const expanded = () => {
    const anchor = menuRequest()?.anchor;
    return !!anchor && 'el' in anchor && anchor.el === button;
  };
  return (
    <button
      type="button"
      ref={(el: HTMLButtonElement) => (button = el)}
      class="ibtn more"
      aria-label={`Actions for ${props.entry.name}`}
      aria-haspopup="menu"
      aria-expanded={expanded() ? 'true' : 'false'}
      title="More actions"
      onClick={(e: MouseEvent) => {
        e.stopPropagation();
        // Safari doesn't focus a clicked button, and the menu gives focus back to what had it.
        button!.focus({ preventScroll: true });
        if (expanded()) closeMenu();
        else props.open({ el: button! });
      }}
      onDblClick={(e: MouseEvent) => e.stopPropagation()}
      // Enter and Space press the button; they must not reach the browser's open and toggle keys.
      onKeyDown={(e: KeyboardEvent) => (e.key === 'Enter' || e.key === ' ') && e.stopPropagation()}
    >
      <Icon name="more" />
    </button>
  );
}
