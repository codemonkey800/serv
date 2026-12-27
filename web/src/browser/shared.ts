import type { JSX } from '@solidjs/web';
import { onCleanup, type Accessor } from 'solid-js';
import type { Entry, Info } from '../api/types';
import { thumbUrl } from '../api/client';
import { rawUrl } from '../app/router';
import { formatSize } from '../lib/format';
import { isEditable } from '../lib/keys';
import type { MenuAnchor } from '../lib/menu';
import type { SizeResponse } from '../api/types';

/** What the browser hands to the list and grid views. */
export interface ViewProps {
  entries: Accessor<Entry[]>;
  /** Index of the entry the keyboard is on, or -1. */
  cursorIndex: Accessor<number>;
  isSelected: (path: string) => boolean;
  /** True while anything is picked by a multi-select input. */
  selecting: Accessor<boolean>;
  /** True while two or more entries are selected. */
  multiple: Accessor<boolean>;
  /** Whether all, none or some of the shown entries are picked. */
  allChecked: Accessor<'true' | 'false' | 'mixed'>;
  /** Picks every shown entry, or clears when every one is picked already. */
  toggleAll: () => void;
  select: (i: number) => void;
  /** Adds the entry to the selection, or removes it. */
  toggle: (i: number) => void;
  /** Selects the range from the anchor to the entry. */
  selectTo: (i: number) => void;
  /** Selects before a right-click menu opens: the entry alone, unless it is one of several selected. */
  contextSelect: (i: number) => void;
  /** The same for a long press, which also starts a multi-selection. */
  pressSelect: (i: number) => void;
  /** Opens the entry's menu, or the batch menu when it is one of several selected. */
  menu: (i: number, anchor: MenuAnchor) => void;
  open: (i: number) => void;
  /** Called once with the view's handle, so keyboard moves can scroll and know the columns. */
  bind: (h: ViewHandle) => void;
  /** Rendered inside the scroll element after the rows or tiles, as a sibling of the listbox. */
  after?: () => JSX.Element;
}

export interface ViewHandle {
  scrollTo: (i: number) => void;
  /** Entries per row: 1 for the list. */
  columns: () => number;
}

/** ARIA boolean attribute value. */
export const ab = (v: boolean): 'true' | 'false' => (v ? 'true' : 'false');

/** Width the views fall back to before the scroll element has been measured (and in jsdom). */
export const INITIAL_RECT = { width: 1024, height: 720 };

/** Narrow layout, matching the mockup's 640px container query. */
export const NARROW = 640;

/** Thumbnail URL for a tile, or null for the kind icon. */
export function thumbSrc(e: Entry, info: Info | undefined): string | null {
  if (e.isDir || !info?.thumbs) return null;
  if (e.mime === 'image/svg+xml' || /\.svg$/i.test(e.name)) return rawUrl(e.path);
  if (e.kind === 'image') return thumbUrl(e.path, 256);
  if ((e.kind === 'video' || e.kind === 'audio') && info.ffmpeg) return thumbUrl(e.path, 256);
  return null;
}

/** Folder size text: `≥ 1.2 GB` when the walk was cut short, a dash when it failed. */
export function sizeText(r: SizeResponse | null): string {
  if (r === null) return '—';
  return (r.partial ? '≥ ' : '') + formatSize(r.bytes);
}

/** How long a touch is held, and how far it may drift, to count as a long press. */
const LONG_PRESS_MS = 500;
const LONG_PRESS_SLOP = 10;

/**
 * True when an event started on a row's or tile's checkbox or `⋯` button, which the row leaves
 * alone. Ignored here rather than stopped there, so that a press on them still closes an open
 * popover.
 */
const onControl = (e: Event) => !!(e.target as Element | null)?.closest?.('.chk, .more');

type RowProps = Pick<
  ViewProps,
  'entries' | 'selecting' | 'select' | 'toggle' | 'selectTo' | 'contextSelect' | 'pressSelect' | 'menu' | 'open'
>;

/**
 * The long press of a touch, timed here because iOS Safari sends no `contextmenu` for one.
 * `fire` runs once per touch, and the click its release sends is dropped. A drift, a scroll, a
 * second finger or an early release means it was no press. Call it from a component body: a pending
 * press ends with the component.
 */
export function createLongPress(fire: (x: number, y: number) => void, available: () => boolean = () => true) {
  /** True once the current touch has been taken as a long press. */
  let pressed = false;
  let stopWaiting: (() => void) | undefined;
  let stopSwallowing: (() => void) | undefined;

  const cancel = () => {
    stopWaiting?.();
    stopWaiting = undefined;
  };

  // The release after a long press can still send a click, to the row or to the menu that opened
  // under the finger. Drop it. The next press or key ends the wait when no click comes.
  const swallowClick = () => {
    stopSwallowing?.();
    const eat = (e: Event) => {
      e.preventDefault();
      e.stopPropagation();
      off();
    };
    const off = () => {
      document.removeEventListener('click', eat, true);
      document.removeEventListener('pointerdown', off, true);
      document.removeEventListener('keydown', off, true);
    };
    document.addEventListener('click', eat, true);
    document.addEventListener('pointerdown', off, true);
    document.addEventListener('keydown', off, true);
    stopSwallowing = off;
  };

  /** Takes the current touch as a long press now: the timer's end, or Android's `contextmenu`. */
  const take = (x: number, y: number) => {
    cancel();
    if (pressed || !available()) return;
    pressed = true;
    swallowClick();
    fire(x, y);
  };

  /** Starts the wait for a touch that went down. */
  const wait = ({ pointerId, clientX: x, clientY: y }: PointerEvent) => {
    const timer = setTimeout(() => take(x, y), LONG_PRESS_MS);
    const move = (e: PointerEvent) => {
      if (e.pointerId === pointerId && Math.hypot(e.clientX - x, e.clientY - y) > LONG_PRESS_SLOP) cancel();
    };
    const end = (e: PointerEvent) => e.pointerId === pointerId && cancel();
    // A second finger, or a scroll, means this was never a press.
    const listen = [
      ['pointermove', move],
      ['pointerup', end],
      ['pointercancel', end],
      ['pointerdown', cancel],
      ['scroll', cancel],
    ] as [string, EventListener][];
    for (const [type, fn] of listen) document.addEventListener(type, fn, true);
    stopWaiting = () => {
      clearTimeout(timer);
      for (const [type, fn] of listen) document.removeEventListener(type, fn, true);
    };
  };

  /** Forgets the last touch: call on every pointer down. */
  const reset = () => {
    cancel();
    pressed = false;
  };

  onCleanup(() => {
    cancel();
    stopSwallowing?.();
  });

  return { reset, wait, take };
}

/**
 * Pointer handling shared by rows and tiles. A click selects, `mod`+click toggles, `Shift`+click
 * selects a range and a double click opens. On touch a tap opens, or toggles while anything is
 * picked, and a long press picks. A touch never starts a native drag, which would take the press
 * over. `Alt`+click and the middle button are left to the browser.
 * Call it from the row's component body: a pending long press ends with the row.
 */
export function pointerHandlers(i: () => number, props: RowProps) {
  let lastPointer = 'mouse';
  const press = createLongPress(
    (x, y) => {
      props.pressSelect(i());
      props.menu(i(), { x, y });
    },
    () => !!props.entries()[i()],
  );

  return {
    onPointerDown: (e: PointerEvent) => {
      press.reset();
      lastPointer = e.pointerType || 'mouse';
      if (lastPointer === 'touch' && !onControl(e)) press.wait(e);
    },
    // A held finger starts a native drag of a draggable row, or of the name link in any row. It
    // cancels the pointer, and with it the long press, and can drop the entry somewhere.
    onDragStart: (e: DragEvent) => {
      if (lastPointer === 'touch') e.preventDefault();
    },
    onClick: (e: MouseEvent) => {
      if (e.altKey || onControl(e)) return;
      // Also keeps a modified click on the name link from opening a tab or a window.
      e.preventDefault();
      if (e.shiftKey) props.selectTo(i());
      else if (e.metaKey || e.ctrlKey) props.toggle(i());
      else if (lastPointer !== 'touch') props.select(i());
      else if (props.selecting()) props.toggle(i());
      else props.open(i());
    },
    onDblClick: (e: MouseEvent) => {
      e.preventDefault();
      // A tap has opened already, or toggled: two quick toggles must not open.
      if (lastPointer === 'touch' || e.shiftKey || e.metaKey || e.ctrlKey) return;
      props.open(i());
    },
    onContextMenu: (e: MouseEvent) => {
      // Android sends this for a long press, before or after the timer. iOS doesn't.
      if (((e as Partial<PointerEvent>).pointerType || lastPointer) === 'touch') {
        if (isEditable(e.target)) return;
        e.preventDefault();
        if (!onControl(e)) press.take(e.clientX, e.clientY);
        return;
      }
      // `Shift` asks for the browser's own menu, and a text field keeps its own.
      if (e.shiftKey || isEditable(e.target) || !props.entries()[i()]) return;
      e.preventDefault();
      props.contextSelect(i());
      props.menu(i(), { x: e.clientX, y: e.clientY });
    },
  };
}

/** Handlers for a row's or tile's checkbox: a click toggles, and nothing else happens. */
export function checkboxHandlers(i: () => number, props: Pick<ViewProps, 'toggle'>) {
  return {
    onClick: (e: MouseEvent) => {
      e.stopPropagation();
      props.toggle(i());
    },
    onDblClick: (e: MouseEvent) => e.stopPropagation(),
    // Keeps focus off a control screen readers can't see, and a press on it from dragging the row.
    onMouseDown: (e: MouseEvent) => e.preventDefault(),
  };
}
