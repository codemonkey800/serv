// One menu for every place that needs one: a popover at a pointer or a button, with submenus, or a
// sheet from the bottom edge on a phone. It only draws and reports: what the items do is the caller's.
import { For, Portal, Show } from '@solidjs/web';
import { createSignal, flush, onCleanup, onSettled, untrack } from 'solid-js';
import { Icon, type IconName } from './icons';
import { placeAt, placeBy, placeSubmenu } from './place';
import { useSheet } from './touch';

export interface MenuChoice {
  id: string;
  label: string;
  hint?: string;
}

export interface MenuItem {
  id: string;
  label: string;
  icon?: IconName;
  /** Shortcut hint shown beside the label. */
  kbd?: string;
  danger?: boolean;
  /** A separator is drawn where this changes between neighbours. */
  group?: string;
  /** A submenu on desktop, an expanding row in the sheet. */
  choices?: MenuChoice[];
}

/** A pointer position, or the button the menu hangs from. */
export type MenuAnchor = { x: number; y: number } | { el: HTMLElement };

/** How long the pointer rests on an item before its submenu opens, or another one closes. */
const HOVER_MS = 150;

const buttons = (el: HTMLElement) => [...el.querySelectorAll<HTMLButtonElement>('.mi')];
const view = () => ({ w: window.innerWidth, h: window.innerHeight });

/**
 * Open while mounted: `onClose` asks the caller to unmount it. The anchor is read once, so a caller
 * that moves the menu mounts a new one.
 */
export function Menu(props: {
  /** aria-label. */
  label: string;
  /** The sheet's heading. */
  title?: string;
  items: MenuItem[];
  anchor: MenuAnchor;
  /** Default: `useSheet()`, read once on open. */
  sheet?: boolean;
  onPick: (item: MenuItem, choice?: string) => void;
  onClose: () => void;
}) {
  const sheet = untrack(() => props.sheet ?? useSheet());
  const anchor = untrack(() => props.anchor);
  const opener = document.activeElement as HTMLElement | null;
  const mount = document.querySelector('.app') ?? document.body;
  /** The item whose choices are showing. */
  const [openId, setOpenId] = createSignal<string | null>(null, { ownedWrite: true });
  const parent = () => props.items.find((i) => i.id === openId() && i.choices);
  let root: HTMLDivElement | undefined;
  let sub: HTMLDivElement | undefined;
  let scrim: HTMLDivElement | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pressedScrim = false;
  onCleanup(() => clearTimeout(timer));

  const itemButton = (id: string) => buttons(root!).find((b) => b.dataset.action === id);
  const focusInSub = () => !!sub?.contains(document.activeElement);
  const refocus = () => {
    if (opener?.isConnected) opener.focus({ preventScroll: true });
  };
  const dismiss = (restore: boolean) => {
    if (restore) refocus();
    props.onClose();
  };
  /** Focus goes back first, so what the action opens can remember it. All in the one click. */
  const pick = (item: MenuItem, choice?: string) => {
    const { onPick } = props;
    dismiss(true);
    if (choice === undefined) onPick(item);
    else onPick(item, choice);
  };

  const openSub = (id: string, focus: boolean) => {
    clearTimeout(timer);
    const held = focusInSub();
    setOpenId(id);
    flush();
    if (!sheet && sub) {
      // Measured unsqueezed at the corner, then moved.
      Object.assign(sub.style, { visibility: 'hidden', left: '0px', top: '0px' });
      const size = sub.getBoundingClientRect();
      const at = placeSubmenu(itemButton(id)!.getBoundingClientRect(), { w: size.width, h: size.height }, view());
      Object.assign(sub.style, { visibility: '', left: `${at.left}px`, top: `${at.top}px` });
    }
    if (focus) (sheet ? root! : sub!).querySelector<HTMLElement>('[data-choice]')?.focus();
    else if (held) itemButton(id)?.focus();
  };
  const closeSub = (focusParent: boolean) => {
    clearTimeout(timer);
    const id = openId();
    if (id === null) return;
    setOpenId(null);
    flush();
    if (focusParent) itemButton(id)?.focus();
  };

  const hover = (e: PointerEvent, item: MenuItem) => {
    if (sheet || e.pointerType === 'touch') return;
    clearTimeout(timer);
    if (openId() === item.id || (!item.choices && openId() === null)) return;
    timer = setTimeout(() => (item.choices ? openSub(item.id, false) : closeSub(focusInSub())), HOVER_MS);
  };

  const onKey = (e: KeyboardEvent) => {
    // Nothing behind an open menu sees a key, handled here or not.
    e.stopPropagation();
    if (e.key === 'Escape') {
      e.preventDefault();
      if (openId() !== null) closeSub(true);
      else dismiss(true);
      return;
    }
    if (e.key === 'Tab') {
      e.preventDefault();
      dismiss(true);
      return;
    }
    const inSub = focusInSub();
    const list = buttons(inSub ? sub! : root!);
    const at = list.indexOf(document.activeElement as HTMLButtonElement);
    let next: HTMLButtonElement | undefined;
    if (e.key === 'ArrowDown') next = list[(at + 1) % list.length];
    else if (e.key === 'ArrowUp') next = list[at <= 0 ? list.length - 1 : at - 1];
    else if (e.key === 'Home') next = list[0];
    else if (e.key === 'End') next = list[list.length - 1];
    else if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
      e.preventDefault();
      if (e.key === 'ArrowLeft') closeSub(true);
      else if (!inSub && list[at]?.getAttribute('aria-haspopup')) openSub(list[at].dataset.action!, true);
      return;
    } else if (e.key.length === 1 && e.key !== ' ' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const letter = e.key.toLowerCase();
      // From the item after the focused one, round to it again.
      next = [...list.slice(at + 1), ...list.slice(0, at + 1)].find((b) =>
        b.querySelector('.mi-l')?.textContent?.toLowerCase().startsWith(letter),
      );
    } else {
      // Enter and Space keep their default, which clicks the focused item.
      return;
    }
    e.preventDefault();
    if (!next) return;
    if (!sheet && !inSub && next.dataset.action !== openId()) closeSub(false);
    next.focus();
  };

  const within = (t: EventTarget | null) =>
    t instanceof Node && !!(scrim?.contains(t) || root?.contains(t) || sub?.contains(t));
  // A press on the menu button this hangs from is left to the button, whose click closes the menu:
  // closing on the way down would have the click open it again.
  const onOwnButton = (t: EventTarget | null) =>
    'el' in anchor && anchor.el.hasAttribute('aria-haspopup') && t instanceof Node && anchor.el.contains(t);
  const onPointer = (e: Event) => {
    if (!within(e.target) && !onOwnButton(e.target)) props.onClose();
  };
  const onScroll = (e: Event) => {
    if (!within(e.target)) dismiss(true);
  };
  // The sheet isn't placed by measurement, and a phone resizes when its toolbar or keyboard moves.
  const onResize = () => {
    if (!sheet) dismiss(true);
  };
  const onBlur = () => props.onClose();

  onSettled(() => {
    const el = root!;
    if (!sheet) {
      const box = el.getBoundingClientRect();
      const size = { w: box.width, h: box.height };
      const at = 'el' in anchor ? placeBy(anchor.el.getBoundingClientRect(), size, view()) : placeAt(anchor, size, view());
      Object.assign(el.style, { visibility: '', left: `${at.left}px`, top: `${at.top}px` });
    }
    buttons(el)[0]?.focus({ preventScroll: true });
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('pointerdown', onPointer, true);
    document.addEventListener('wheel', onScroll, { capture: true, passive: true });
    window.addEventListener('resize', onResize);
    window.addEventListener('blur', onBlur);
    // A scroll made just before opening, such as bringing the row into view, reports a frame later.
    const frame = requestAnimationFrame(() => document.addEventListener('scroll', onScroll, true));
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('pointerdown', onPointer, true);
      document.removeEventListener('wheel', onScroll, true);
      document.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
      window.removeEventListener('blur', onBlur);
    };
  });

  // The parent is asked for at the click: parents sharing a `choices` list share a submenu's rows.
  const choiceButton = (item: () => MenuItem, c: MenuChoice, cls: string) => (
    <button type="button" class={cls} role="menuitem" data-choice={c.id} onClick={() => pick(item(), c.id)}>
      <span class="mi-l">{c.label}</span>
      <Show when={c.hint}>
        <small>{c.hint}</small>
      </Show>
    </button>
  );

  const rows = () => (
    <For each={props.items}>
      {(item, i) => {
        const expanded = () => openId() === item.id;
        return (
          <>
            <Show when={i() > 0 && props.items[i() - 1].group !== item.group}>
              <div class="msep" role="separator" />
            </Show>
            <button
              type="button"
              class={['mi', { dng: item.danger }]}
              role="menuitem"
              data-action={item.id}
              aria-haspopup={item.choices ? 'menu' : undefined}
              aria-expanded={item.choices ? (expanded() ? 'true' : 'false') : undefined}
              onPointerEnter={(e: PointerEvent) => hover(e, item)}
              onPointerLeave={() => clearTimeout(timer)}
              onClick={() => {
                if (!item.choices) pick(item);
                else if (!sheet) openSub(item.id, true);
                else if (expanded()) closeSub(false);
                else openSub(item.id, false);
              }}
            >
              <Show when={item.icon}>{(name) => <Icon name={name()} />}</Show>
              <span class="mi-l">{item.label}</span>
              <Show when={!sheet && item.kbd}>
                <small>{item.kbd}</small>
              </Show>
              <Show when={item.choices}>
                <Icon name={sheet && expanded() ? 'chd' : 'chr'} />
              </Show>
            </button>
            <Show when={sheet && expanded() && item.choices}>
              <div role="group" aria-label={item.label}>
                <For each={item.choices}>{(c) => choiceButton(() => item, c, 'mi sub')}</For>
              </div>
            </Show>
          </>
        );
      }}
    </For>
  );

  return (
    <Portal mount={mount}>
      {sheet ? (
        <div
          class="sheet-scrim"
          role="presentation"
          ref={(el: HTMLDivElement) => (scrim = el)}
          // A press that starts and ends here. Lifting the finger of the long press that opened the
          // sheet has no start here, and closing on the way down would let the click fall through.
          onPointerDown={(e: PointerEvent) => (pressedScrim = e.target === e.currentTarget)}
          onClick={(e: MouseEvent) => {
            if (pressedScrim && e.target === e.currentTarget) dismiss(true);
            pressedScrim = false;
          }}
          onContextMenu={(e: MouseEvent) => e.preventDefault()}
        >
          <div class="menu cmenu sheet" role="menu" aria-label={props.label} ref={(el: HTMLDivElement) => (root = el)}>
            <Show when={props.title}>
              <div class="sheet-h">{props.title}</div>
            </Show>
            {rows()}
          </div>
        </div>
      ) : (
        <>
          <div
            class="menu cmenu"
            role="menu"
            aria-label={props.label}
            style="visibility:hidden;left:0;top:0"
            ref={(el: HTMLDivElement) => (root = el)}
            onContextMenu={(e: MouseEvent) => e.preventDefault()}
          >
            {rows()}
          </div>
          <Show when={parent()}>
            {(item) => (
              <div
                class="menu cmenu sub"
                role="menu"
                aria-label={item().label}
                ref={(el: HTMLDivElement) => (sub = el)}
                onPointerEnter={() => clearTimeout(timer)}
                onContextMenu={(e: MouseEvent) => e.preventDefault()}
              >
                <For each={item().choices}>{(c) => choiceButton(item, c, 'mi')}</For>
              </div>
            )}
          </Show>
        </>
      )}
    </Portal>
  );
}
