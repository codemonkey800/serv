// "Move to…": a folder picker. It starts in the entry's folder and lists that folder's subfolders;
// the folder open in the picker is the destination. Composed from the rename dialog's frame and
// the delete dialog's item list (docs/design/README.md).
import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal } from 'solid-js';
import { list, listings } from '../api/cache';
import { isAbort } from '../api/error';
import type { Entry, Listing } from '../api/types';
import { showHidden } from '../browser/order';
import { ab } from '../browser/shared';
import { Icon, KindIcon } from '../lib/icons';
import { toast } from '../lib/toast';
import { errorText, Scrim } from './Dialogs';
import { parentDir } from './names';

type Load = { status: 'loading' } | { status: 'ok'; listing: Listing } | { status: 'error'; message: string };

const byName = (a: Entry, b: Entry) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' });

/** The listing can indicate a possible move. The server knows whether the rules differ. */
export function canMoveInto(entry: Entry, { can }: Listing): boolean {
  return can.includes('rename') || (can.includes('upload') && (!entry.isDir || can.includes('mkdir')));
}

export function MoveDialog(props: {
  entry: Entry;
  /** Moves the entry into the folder; a rejection keeps the dialog open with its message. */
  onMove: (dest: string) => Promise<unknown>;
  onClose: () => void;
}) {
  const name = props.entry.name;
  const home = parentDir(props.entry.path);
  const [dir, setDir] = createSignal(home, { ownedWrite: true });
  const [load, setLoad] = createSignal<Load>({ status: 'loading' }, { ownedWrite: true });
  const [serverErr, setServerErr] = createSignal<string | null>(null, { ownedWrite: true });
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  let box: HTMLDivElement | undefined;
  let moveBtn: HTMLButtonElement | undefined;
  const id = `wmv-${Math.random().toString(36).slice(2, 8)}`;

  const rows = () => [...(box?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])];
  const focusFirst = () => (rows()[0] ?? moveBtn)?.focus();

  // Load the open folder, dropping the previous request. A cached listing shows at once.
  createEffect(dir, (d) => {
    setServerErr(null);
    const hidden = showHidden();
    const hit = listings.get(d, hidden);
    if (hit) {
      setLoad({ status: 'ok', listing: hit });
      return;
    }
    setLoad({ status: 'loading' });
    const ctrl = new AbortController();
    list(d, { hidden }, ctrl.signal).then(
      (l) => {
        if (!ctrl.signal.aborted) setLoad({ status: 'ok', listing: l });
      },
      (e) => {
        if (isAbort(e) || ctrl.signal.aborted) return;
        setLoad({ status: 'error', message: errorText(e) });
      },
    );
    return () => ctrl.abort();
  });
  // The first row takes focus on open and after each load.
  createEffect(
    () => load().status,
    (s) => {
      if (s !== 'loading') focusFirst();
    },
  );

  const folders = createMemo(() => {
    const l = load();
    return l.status === 'ok' ? l.listing.entries.filter((e) => e.isDir).sort(byName) : [];
  });

  /** Why Move here is off, or null when it is on. Courtesy only: the server decides. */
  const blocked = (): { text: string; err?: boolean } | null => {
    const l = load();
    if (l.status === 'error') return { text: l.message, err: true };
    if (l.status === 'loading') return { text: '' };
    if (dir() === home) return { text: "It's already in this folder." };
    if (l.listing.entries.some((e) => e.name === name))
      return { text: `An item named “${name}” already exists here.` };
    if (!canMoveInto(props.entry, l.listing)) return { text: "Moving into this folder isn't allowed." };
    return null;
  };
  const shown = () => (serverErr() ? { text: serverErr()!, err: true } : blocked());

  const open = (d: string) => {
    if (!busy()) setDir(d);
  };
  const go = () => {
    if (busy() || blocked()) return;
    const d = dir();
    setBusy(true);
    setServerErr(null);
    props.onMove(d).then(
      () => {
        toast(`Moved “${name}” to ${d}`);
        props.onClose();
      },
      (x) => {
        const msg = errorText(x);
        setServerErr(msg);
        setBusy(false);
        toast(msg, { kind: 'error' });
      },
    );
  };

  const onKey = (e: KeyboardEvent) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const list = rows().filter((b) => b.closest('.mv-list'));
    if (!list.length) return;
    const at = list.indexOf(document.activeElement as HTMLButtonElement);
    const next = e.key === 'ArrowDown' ? Math.min(at + 1, list.length - 1) : Math.max(at - 1, 0);
    e.preventDefault();
    e.stopPropagation();
    list[at < 0 ? 0 : next]?.focus();
  };

  return (
    <Scrim onClose={props.onClose}>
      <div class="dlg" role="dialog" aria-modal="true" aria-label={`Move ${name}`} aria-describedby={id}>
        <h2>Move “{name}”</h2>
        <p>
          Move it to <span class="path">{dir()}</span>
        </p>
        <div>
          <div class="dl-list mv-list" role="group" aria-label="Folders" aria-busy={ab(load().status === 'loading')} ref={(el: HTMLDivElement) => (box = el)} onKeyDown={onKey}>
            <Show when={dir() !== '/'}>
              <button type="button" class="mv-up" disabled={busy()} onClick={() => open(parentDir(dir()))}>
                <Icon name="chl" />
                <span class="dl-nm">Up to {parentDir(dir())}</span>
              </button>
            </Show>
            <Show when={load().status === 'loading'}>
              <div class="mv-note">
                <i class="spin" role="status" aria-label="Loading folders" />
              </div>
            </Show>
            <Show when={load().status === 'ok' && folders().length === 0}>
              <div class="mv-note">No folders here.</div>
            </Show>
            <For each={folders()}>
              {(f) => (
                <button
                  type="button"
                  data-path={f.path}
                  disabled={busy() || (props.entry.isDir && f.path === props.entry.path)}
                  onClick={() => open(f.path)}
                >
                  <KindIcon kind="directory" />
                  <span class="dl-nm">{f.name}</span>
                </button>
              )}
            </For>
          </div>
          <div class={'hint' + (shown()?.err ? ' err' : '')} id={id}>
            <Show when={shown()?.text}>
              {(t) => (
                <>
                  <Show when={shown()?.err}>
                    <Icon name="alert" />
                  </Show>
                  {t()}
                </>
              )}
            </Show>
          </div>
        </div>
        <div class="acts">
          <button class="btn" type="button" onClick={() => props.onClose()}>
            Cancel
          </button>
          <button class="btn pri" type="button" ref={(el: HTMLButtonElement) => (moveBtn = el)} disabled={busy() || !!blocked()} onClick={go}>
            Move here
          </button>
        </div>
      </div>
    </Scrim>
  );
}
