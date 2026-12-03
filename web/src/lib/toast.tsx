import { For } from '@solidjs/web';
import { createSignal } from 'solid-js';

export interface ToastItem {
  id: number;
  message: string;
  kind: 'info' | 'error';
}

const [toasts, setToasts] = createSignal<ToastItem[]>([]);
let nextId = 1;

export function dismissToast(id: number) {
  setToasts((l) => l.filter((t) => t.id !== id));
}

/** Shows a message. Errors stay longer. Returns the toast id. */
export function toast(message: string, opts: { kind?: 'info' | 'error'; timeout?: number } = {}): number {
  const kind = opts.kind ?? 'info';
  const id = nextId++;
  setToasts((l) => [...l, { id, message, kind }]);
  const timeout = opts.timeout ?? (kind === 'error' ? 6000 : 3000);
  if (timeout > 0) setTimeout(() => dismissToast(id), timeout);
  return id;
}

export const toastItems = toasts;

export function ToastHost() {
  return (
    <div class="toasts" role="status" aria-live="polite">
      <For each={toasts()}>
        {(t) => (
          <div class={'toast ' + t.kind}>
            <span>{t.message}</span>
            <button aria-label="Dismiss" onClick={() => dismissToast(t.id)}>
              ×
            </button>
          </div>
        )}
      </For>
    </div>
  );
}
