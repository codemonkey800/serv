// Dragging a row or tile onto a folder of the same listing moves it there. Delegated on the browser
// root, so the browser itself stays unaware of writes. An internal drag carries only MOVE_TYPE and
// never `Files`, which is what keeps it away from the upload overlay and the upload drop.
import { createSignal, onCleanup, onSettled } from 'solid-js';
import type { Entry } from '../api/types';
import type { BrowserHandle } from '../browser/hooks';
import { toast } from '../lib/toast';
import { errorText } from './Dialogs';

export const MOVE_TYPE = 'application/x-serv-move';

const [target, setTarget] = createSignal<string | null>(null, {
  ownedWrite: true,
});

/** The path of the folder row or tile a drag is over right now, or null. Reactive. */
export const dragTarget = target;

export function MoveDrag(props: {
  handle: BrowserHandle;
  enabled: () => boolean;
  onMove: (entry: Entry, destDir: string) => Promise<unknown>;
}) {
  onSettled(() => {
    const root = props.handle.root;
    let dragged: Entry | null = null;

    const ours = (e: DragEvent) => !!dragged && [...(e.dataTransfer?.types ?? [])].includes(MOVE_TYPE);
    const entryAt = (el: EventTarget | null): Entry | undefined => {
      const path = (el as Element | null)?.closest?.('[data-path]')?.getAttribute('data-path');
      return path ? props.handle.entries().find((x) => x.path === path) : undefined;
    };
    const folderAt = (e: DragEvent) => {
      const t = entryAt(e.target);
      return t?.isDir && t.path !== dragged?.path ? t : undefined;
    };
    const reset = () => {
      dragged = null;
      setTarget(null);
    };

    const start = (e: DragEvent) => {
      reset();
      // Only a row that is draggable right now starts a move, and not a drag that began in a
      // field inside it: selecting text in the inline rename input is not a move.
      const t = e.target as Node | null;
      const el = t instanceof Element ? t : (t?.parentElement ?? null);
      const row = el?.closest('[data-path]');
      if (row?.getAttribute('draggable') !== 'true') return;
      if (el?.closest('input, textarea, [contenteditable]:not([contenteditable=false])')) return;
      const entry = entryAt(e.target);
      if (!entry || !props.enabled() || !e.dataTransfer) return;
      e.dataTransfer.setData(MOVE_TYPE, entry.path);
      e.dataTransfer.effectAllowed = 'move';
      dragged = entry;
    };
    const over = (e: DragEvent) => {
      if (!ours(e)) return;
      const t = folderAt(e);
      if (!t || !props.enabled()) {
        setTarget(null);
        return;
      }
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
      setTarget(t.path);
    };
    const leave = (e: DragEvent) => {
      if (!ours(e) || target() === null) return;
      const row = (e.target as Element | null)?.closest?.('[data-path]');
      const into = e.relatedTarget as Node | null;
      if (row?.getAttribute('data-path') === target() && !(into && row.contains(into))) setTarget(null);
    };
    const drop = (e: DragEvent) => {
      if (!ours(e)) return;
      const entry = dragged;
      const t = folderAt(e);
      reset();
      if (!entry || !t || !props.enabled()) return;
      e.preventDefault();
      props.onMove(entry, t.path).then(
        () => toast(`Moved “${entry.name}” to ${t.path}`),
        (x) => toast(errorText(x), { kind: 'error' }),
      );
    };

    root.addEventListener('dragstart', start);
    root.addEventListener('dragenter', over);
    root.addEventListener('dragover', over);
    root.addEventListener('dragleave', leave);
    root.addEventListener('drop', drop);
    root.addEventListener('dragend', reset);
    return () => {
      root.removeEventListener('dragstart', start);
      root.removeEventListener('dragenter', over);
      root.removeEventListener('dragover', over);
      root.removeEventListener('dragleave', leave);
      root.removeEventListener('drop', drop);
      root.removeEventListener('dragend', reset);
      reset();
    };
  });
  onCleanup(() => setTarget(null));
  return null;
}
