import type { JSX } from '@solidjs/web';
import type { Entry } from '../api/types';

export type { Entry };

/**
 * Every viewer calls `preventDefault()` on pointer events it consumes (pan, zoom, scrub), so the
 * frame's swipe-to-navigate ignores them.
 */
export interface ViewerProps {
  /** The file shown. Zip entries are synthesized into an Entry. */
  entry: Entry;
  /** URL of its bytes: the raw URL or a /__serv/zip/entry URL. */
  src: string;
  /** Files in the same folder or archive prefix, in the current sort order. */
  siblings: Entry[];
  /** True until the folder or archive listing is in, while `siblings` holds only this file. */
  pending?: boolean;
  /** Advance to the next file (audio, video, slideshow). */
  onEnded: () => void;
  /** Toolbar buttons this viewer adds. */
  setActions: (a: ViewerAction[]) => void;
  /** Present only when the file may be edited here: the caller holds `edit`, it is a real file. */
  edit?: EditProps;
}

export interface EditProps {
  /** The size cap in bytes (`info.maxEdit`). */
  maxBytes: number;
  /** Called after each save with the entry the server returned. */
  onSaved: (e: Entry) => void;
  /** Reports unsaved changes, so the frame can lock navigation. */
  setDirty: (d: boolean) => void;
}

export interface ViewerAction {
  id: string;
  label: string;
  icon?: JSX.Element;
  key?: string;
  active?: boolean;
  run: () => void;
}
