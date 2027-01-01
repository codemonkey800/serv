// Dragging a row or tile onto a folder of the same listing moves it there, with the rest of the
// selection when it is one of several selected. Delegated on the browser root, so the browser itself
// stays unaware of writes. An internal drag carries only MOVE_TYPE and never `Files`, which is what
// keeps it away from the upload overlay and the upload drop.
import { createSignal, onCleanup, onSettled } from 'solid-js';
import { list, listings } from '../api/cache';
import type { Entry, Listing } from '../api/types';
import type { BrowserHandle } from '../browser/hooks';
import { showHidden } from '../browser/order';
import { toast } from '../lib/toast';
import { errorText } from './Dialogs';
import { canMoveInto, movableInto } from './MoveDialog';

export const MOVE_TYPE = 'application/x-serv-move';

const [target, setTarget] = createSignal<string | null>(null, {
  ownedWrite: true,
});

/** The path of the folder row or tile a drag is over right now, or null. Reactive. */
export const dragTarget = target;

/** What follows the pointer while several entries are dragged: the grabbed name and how many go. */
function dragImage(name: string, count: number): HTMLElement {
  const el = document.createElement('div');
  el.className = 'drag-img';
  el.setAttribute('aria-hidden', 'true');
  const label = document.createElement('span');
  label.textContent = name;
  const badge = document.createElement('b');
  badge.textContent = count.toLocaleString();
  el.append(label, badge);
  return el;
}

export function MoveDrag(props: {
  handle: BrowserHandle;
  enabled: () => boolean;
  onMove: (entry: Entry, destDir: string) => Promise<unknown>;
  /** Moves a dragged selection, which reports its own outcome. */
  onMoveMany: (entries: Entry[], destDir: string) => void;
}) {
  onSettled(() => {
    const root = props.handle.root;
    /** The entries being dragged, empty when nothing of ours is. */
    let dragged: Entry[] = [];
    let image: HTMLElement | undefined;
    let disposed = false;
    let unwatchTarget: (() => void) | undefined;
    const requests = new Map<string, ReturnType<typeof loadDestination>>();

    const showTarget = (path: string | null) => {
      if (target() === path) return;
      unwatchTarget?.();
      unwatchTarget = path ? listings.onInvalidate(path, () => showTarget(null)) : undefined;
      setTarget(path);
    };

    function loadDestination(path: string, hidden: boolean, key: string) {
      const controller = new AbortController();
      const unwatch = listings.onInvalidate(path, () => {
        controller.abort();
        if (requests.get(key)?.controller === controller) requests.delete(key);
      });
      // A destination can allow writes even if we can't read its listing. In that case
      // let the move request get the server's decision.
      const result = list(path, { hidden }, controller.signal)
        .catch(() => undefined)
        .finally(() => {
          unwatch();
          if (requests.get(key)?.controller === controller) requests.delete(key);
        });
      return { result, controller };
    }

    const destination = (path: string, hidden: boolean) => {
      const key = JSON.stringify([path, hidden]);
      const pending = requests.get(key);
      if (pending) return pending;
      const request = loadDestination(path, hidden, key);
      requests.set(key, request);
      return request;
    };

    const ours = (e: DragEvent) => dragged.length > 0 && [...(e.dataTransfer?.types ?? [])].includes(MOVE_TYPE);
    const entryAt = (el: EventTarget | null): Entry | undefined => {
      const path = (el as Element | null)?.closest?.('[data-path]')?.getAttribute('data-path');
      return path ? props.handle.entries().find((x) => x.path === path) : undefined;
    };
    const folderAt = (e: DragEvent) => {
      const t = entryAt(e.target);
      return t?.isDir && !dragged.some((x) => x.path === t.path) ? t : undefined;
    };
    // One entry goes even when its name is taken there, so the server can say so. A set needs a
    // folder that takes at least one of them.
    const takes = (entries: Entry[], listing: Listing) =>
      entries.length > 1 ? movableInto(entries, listing).length > 0 : canMoveInto(entries[0], listing);
    const reset = (keep?: ReturnType<typeof loadDestination>) => {
      dragged = [];
      image?.remove();
      image = undefined;
      for (const request of requests.values()) {
        if (request !== keep) request.controller.abort();
      }
      requests.clear();
      showTarget(null);
    };

    const start = (e: DragEvent) => {
      reset();
      // The row has refused it: a held finger is a long press, not a drag.
      if (e.defaultPrevented) return;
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
      // Grabbing one of several selected entries takes them all. Any other entry goes alone, and the
      // selection is left as it is.
      const selection = props.handle.selection();
      const several = selection.length > 1 && selection.some((x) => x.path === entry.path);
      dragged = several ? selection : [entry];
      if (several && typeof e.dataTransfer.setDragImage === 'function') {
        // The browser only pictures an element that is in the document.
        image = dragImage(entry.name, selection.length);
        document.body.append(image);
        e.dataTransfer.setDragImage(image, 16, 16);
      }
    };
    const over = (e: DragEvent) => {
      const entries = dragged;
      if (!ours(e)) return;
      const t = folderAt(e);
      if (!t || !props.enabled()) {
        showTarget(null);
        return;
      }
      const hidden = showHidden();
      const listing = listings.get(t.path, hidden);
      if (listing && !takes(entries, listing)) {
        showTarget(null);
        return;
      }
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
      if (target() === t.path) return;
      showTarget(t.path);
      if (!listing) {
        const request = destination(t.path, hidden);
        void request.result.then((loaded) => {
          if (
            !request.controller.signal.aborted && dragged === entries && target() === t.path &&
            showHidden() === hidden && loaded && listings.get(t.path, hidden) === loaded && !takes(entries, loaded)
          ) {
            showTarget(null);
          }
        });
      }
    };
    const leave = (e: DragEvent) => {
      if (!ours(e) || target() === null) return;
      const row = (e.target as Element | null)?.closest?.('[data-path]');
      const into = e.relatedTarget as Node | null;
      if (row?.getAttribute('data-path') === target() && !(into && row.contains(into))) showTarget(null);
    };
    const drop = async (e: DragEvent) => {
      if (!ours(e)) return;
      const entries = dragged;
      const t = folderAt(e);
      const hidden = showHidden();
      const listing = t && listings.get(t.path, hidden);
      const allowed = t && props.enabled() && (!listing || takes(entries, listing));
      const pending = allowed && !listing ? destination(t.path, hidden) : undefined;
      reset(pending);
      if (!t || !allowed) return;
      e.preventDefault();
      if (pending) {
        const unwatch = listings.onInvalidate(t.path, () => pending.controller.abort());
        let loaded: Listing | undefined;
        try {
          loaded = await pending.result;
        } finally {
          unwatch();
        }
        if (disposed || pending.controller.signal.aborted || showHidden() !== hidden || !props.enabled()) return;
        if (loaded && !takes(entries, listings.get(t.path, hidden) ?? loaded)) return;
      }
      if (entries.length > 1) return props.onMoveMany(entries, t.path);
      const [entry] = entries;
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
    const end = () => reset();
    root.addEventListener('dragend', end);
    return () => {
      root.removeEventListener('dragstart', start);
      root.removeEventListener('dragenter', over);
      root.removeEventListener('dragover', over);
      root.removeEventListener('dragleave', leave);
      root.removeEventListener('drop', drop);
      root.removeEventListener('dragend', end);
      disposed = true;
      reset();
    };
  });
  onCleanup(() => setTarget(null));
  return null;
}
