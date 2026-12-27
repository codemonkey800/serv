// The modal backdrop every dialog sits on. The dialog frame itself is `.dlg` in styles/base.css.
import type { JSX } from '@solidjs/web';
import { onCleanup } from 'solid-js';
import { useShortcut } from './keys';

/**
 * `onClose` runs on Escape; a press outside the dialog runs `onOutside` when given, else `onClose`.
 * Once gone, focus goes back to what had it when the dialog opened, if that is still there.
 */
export function Scrim(props: { onClose: () => void; onOutside?: () => void; children: JSX.Element }) {
  useShortcut('Escape', () => props.onClose(), { scope: 'dialog', inInput: true });
  // Read before the dialog's own field or button takes focus.
  const opener = document.activeElement as HTMLElement | null;
  onCleanup(() =>
    // After the dialog has left the document, and only if nothing else claimed focus on the way.
    queueMicrotask(() => {
      if (document.activeElement === document.body && opener?.isConnected) opener.focus({ preventScroll: true });
    }),
  );
  return (
    <div
      class="scrim"
      role="presentation"
      onMouseDown={(e: MouseEvent) => {
        if (e.target === e.currentTarget) (props.onOutside ?? props.onClose)();
      }}
    >
      {props.children}
    </div>
  );
}
