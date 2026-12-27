// The modal backdrop every dialog sits on. The dialog frame itself is `.dlg` in styles/base.css.
import type { JSX } from '@solidjs/web';
import { useShortcut } from './keys';

/** `onClose` runs on Escape; a press outside the dialog runs `onOutside` when given, else `onClose`. */
export function Scrim(props: { onClose: () => void; onOutside?: () => void; children: JSX.Element }) {
  useShortcut('Escape', () => props.onClose(), { scope: 'dialog', inInput: true });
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
