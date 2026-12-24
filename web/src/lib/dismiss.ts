import { onCleanup } from 'solid-js';

/**
 * Closes an open popover the way every popover here closes: Escape (which also returns focus and
 * never reaches the shortcuts), a press outside `root`, and the window losing focus. Presses inside
 * an iframe, such as the HTML viewer's, never reach this document, but they blur the window.
 * Listens until the calling component is disposed.
 */
export function useDismiss(open: () => boolean, root: () => Node | undefined, close: (refocus?: boolean) => void) {
  const onPointer = (e: PointerEvent) => {
    if (open() && !root()?.contains(e.target as Node)) close();
  };
  const onKey = (e: KeyboardEvent) => {
    if (!open() || e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    close(true);
  };
  const onBlur = () => {
    if (open()) close();
  };
  document.addEventListener('pointerdown', onPointer);
  document.addEventListener('keydown', onKey, true);
  window.addEventListener('blur', onBlur);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onPointer);
    document.removeEventListener('keydown', onKey, true);
    window.removeEventListener('blur', onBlur);
  });
}

/** Lets one popover be opened from somewhere other than its own button, such as the viewer's `⋯`. */
export interface PopHandle {
  /** Opens or closes the popover. Closing with Escape focuses `from`. */
  toggle: (from?: HTMLElement) => void;
}
