// "Move to…" and "Copy to…": a folder picker. It starts in the entries' folder and lists that folder's
// subfolders; the folder open in the picker is the destination. Composed from the rename dialog's
// frame and the delete dialog's item list (docs/design/README.md).
import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, untrack } from 'solid-js';
import { list, listings } from '../api/cache';
import { isAbort } from '../api/error';
import { currentInfo } from '../api/info';
import type { Entry, Listing } from '../api/types';
import { showHidden } from '../browser/order';
import { ab } from '../browser/shared';
import { Icon, KindIcon } from '../lib/icons';
import { toast } from '../lib/toast';
import { stoppedText } from './CopyProgress';
import { errorText, Scrim } from './Dialogs';
import { parentDir } from './names';

type Load = { status: 'loading' } | { status: 'ok'; listing: Listing } | { status: 'error'; message: string };

const byName = (a: Entry, b: Entry) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' });

/** The listing can indicate a possible move. The server knows whether the rules differ. */
export function canMoveInto(entry: Entry, { can }: Listing): boolean {
  return can.includes('rename') || (can.includes('upload') && (!entry.isDir || can.includes('mkdir')));
}

/** The same for a copy, which makes a new file or folder there. */
export function canCopyInto(entry: Entry, { can }: Listing): boolean {
  return can.includes(entry.isDir ? 'mkdir' : 'upload');
}

const namesIn = (listing: Listing) => new Set(listing.entries.map((e) => e.name));

/** The entries that could move into the folder of `listing`: the name is free and the grants allow it. */
export function movableInto(entries: readonly Entry[], listing: Listing): Entry[] {
  const taken = namesIn(listing);
  return entries.filter((e) => !taken.has(e.name) && canMoveInto(e, listing));
}

export function MoveDialog(props: {
  /** One or more entries of one folder. A copy takes one. */
  entries: Entry[];
  verb?: 'move' | 'copy';
  /**
   * Moves or copies them into the folder. For one entry a rejection keeps the dialog open with its
   * message; several report their own outcome, so this resolves as soon as they have started. A
   * copy is stopped through `signal`, and whoever runs it reports what was copied.
   */
  onMove: (dest: string, signal: AbortSignal) => Promise<unknown>;
  onClose: () => void;
}) {
  // The entries and the verb are fixed for the life of the dialog.
  const entries = untrack(() => props.entries);
  const copying = untrack(() => props.verb === 'copy');
  const Verb = copying ? 'Copy' : 'Move';
  const several = entries.length > 1;
  const name = entries[0].name;
  const home = parentDir(entries[0].path);
  const label = several ? `${Verb} ${entries.length.toLocaleString()} items` : `${Verb} ${name}`;
  // A selected folder is no destination, which keeps everything under it out of reach too.
  const folderPaths = new Set(entries.filter((e) => e.isDir).map((e) => e.path));
  const [dir, setDir] = createSignal(home, { ownedWrite: true });
  const [load, setLoad] = createSignal<Load>({ status: 'loading' }, { ownedWrite: true });
  const [serverErr, setServerErr] = createSignal<string | null>(null, { ownedWrite: true });
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  const [stopping, setStopping] = createSignal(false, { ownedWrite: true });
  /** A copy is one long request, which only Stop may end. */
  const running = () => copying && busy();
  let ctrl: AbortController | undefined;
  onCleanup(() => ctrl?.abort());
  let cancelBtn: HTMLButtonElement | undefined;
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

  /** How many of several entries have their name taken in the open folder, as a sentence or ''. */
  const takenText = (listing: Listing) => {
    const taken = namesIn(listing);
    const n = entries.filter((e) => taken.has(e.name)).length;
    if (!n) return '';
    const of = `${n.toLocaleString()} of ${entries.length.toLocaleString()}`;
    return `${of} already ${n === 1 ? 'exists' : 'exist'} here and won't be moved.`;
  };
  /** Why Move here or Copy here is off, or null when it is on. Courtesy only: the server decides. */
  const blocked = (): { text: string; err?: boolean } | null => {
    const l = load();
    if (l.status === 'error') return { text: l.message, err: true };
    if (l.status === 'loading') return { text: '' };
    // With several served folders, `/` only lists them.
    if (dir() === '/' && currentInfo()?.multiRoot) return { text: `Choose a folder to ${copying ? 'copy' : 'move'} into.` };
    if (copying) {
      if (dir() === home) return { text: "It's already in this folder. Use Duplicate for a copy here." };
      if (namesIn(l.listing).has(name)) return { text: `An item named “${name}” already exists here.` };
      return canCopyInto(entries[0], l.listing) ? null : { text: "Copying into this folder isn't allowed." };
    }
    if (dir() === home) return { text: several ? "They're already in this folder." : "It's already in this folder." };
    if (movableInto(entries, l.listing).length) return null;
    if (several) return { text: takenText(l.listing) || "Moving into this folder isn't allowed." };
    if (namesIn(l.listing).has(name)) return { text: `An item named “${name}” already exists here.` };
    return { text: "Moving into this folder isn't allowed." };
  };
  const shown = (): { text: string; err?: boolean } | null => {
    if (serverErr()) return { text: serverErr()!, err: true };
    const why = blocked();
    const l = load();
    // With Move here on, the hint still says which entries will be left behind.
    return why || l.status !== 'ok' || copying ? why : { text: takenText(l.listing) };
  };

  const open = (d: string) => {
    if (!busy()) setDir(d);
  };
  const go = () => {
    if (busy() || blocked()) return;
    const d = dir();
    setBusy(true);
    setStopping(false);
    setServerErr(null);
    ctrl = new AbortController();
    // Copy here is off now, so focus would be lost: Stop takes it.
    if (copying) queueMicrotask(() => cancelBtn?.focus());
    props.onMove(d, ctrl.signal).then(
      () => {
        if (!several && !copying) toast(`Moved “${name}” to ${d}`);
        props.onClose();
      },
      (x) => {
        if (isAbort(x)) {
          toast(stoppedText(name, d, entries[0].isDir));
          props.onClose();
          return;
        }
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
    <Scrim onClose={() => !running() && props.onClose()}>
      <div class="dlg" role="dialog" aria-modal="true" aria-label={label} aria-describedby={id}>
        <h2>{several ? label : `${Verb} “${name}”`}</h2>
        <p>
          {Verb} {several ? 'them' : 'it'} to <span class="path">{dir()}</span>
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
                  disabled={busy() || folderPaths.has(f.path)}
                  onClick={() => open(f.path)}
                >
                  <KindIcon kind="directory" />
                  <span class="dl-nm">{f.name}</span>
                </button>
              )}
            </For>
          </div>
          <div class={'hint' + (shown()?.err ? ' err' : '')} id={id}>
            <Show
              when={running()}
              fallback={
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
              }
            >
              <i class="spin" aria-hidden="true" />
              <span role="status">Copying… A large folder takes a while.</span>
            </Show>
          </div>
        </div>
        <div class="acts">
          <button
            class="btn"
            type="button"
            ref={(el: HTMLButtonElement) => (cancelBtn = el)}
            disabled={running() && stopping()}
            onClick={() => {
              if (!running()) return props.onClose();
              setStopping(true);
              ctrl?.abort();
            }}
          >
            {running() ? 'Stop' : 'Cancel'}
          </button>
          <button class="btn pri" type="button" ref={(el: HTMLButtonElement) => (moveBtn = el)} disabled={busy() || !!blocked()} onClick={go}>
            {Verb} here
          </button>
        </div>
      </div>
    </Scrim>
  );
}
