import type { JSX } from '@solidjs/web';
import type { Accessor } from 'solid-js';
import type { Entry, Info } from '../api/types';
import { thumbUrl } from '../api/client';
import { rawUrl } from '../app/router';
import { formatSize } from '../lib/format';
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
  select: (i: number) => void;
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

/**
 * Pointer handling shared by rows and tiles: a click selects and a double click opens, except on
 * touch, where a tap opens. A modified click is left to the browser (new tab on the name link).
 */
export function pointerHandlers(i: () => number, props: Pick<ViewProps, 'select' | 'open'>) {
  let lastPointer = 'mouse';
  return {
    onPointerDown: (e: PointerEvent) => {
      lastPointer = e.pointerType || 'mouse';
    },
    onClick: (e: MouseEvent) => {
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      e.preventDefault();
      if (lastPointer === 'touch') props.open(i());
      else props.select(i());
    },
    onDblClick: (e: MouseEvent) => {
      e.preventDefault();
      props.open(i());
    },
  };
}
