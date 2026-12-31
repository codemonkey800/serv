// The Save to Photos dialog: loads the files into memory, then hands them to the share sheet.
// `share()` needs a recent tap, so a load that outlasts the one that started it ends on a second
// button. One host for the app, since the file menus and the viewer both open it.
import { Match, Show, Switch } from '@solidjs/web';
import { createEffect, createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { entry, mode, path } from '../app/router';
import { Scrim } from '../lib/dialog';
import { formatSize } from '../lib/format';
import {
  loadFile,
  MAX_SAVE_BYTES,
  MAX_SAVE_FILES,
  overLimit,
  SaveError,
  shareFiles,
  type SaveItem,
} from './photos';
import './save.css';

/** A load that takes less than this shows no dialog. */
export const SHOW_DELAY_MS = 400;

export interface SaveRequest {
  items: SaveItem[];
  /** How many selected entries are not among the items. */
  skipped?: number;
  /** Starts the normal download of the same thing. */
  download: () => void;
}

const [request, setRequest] = createSignal<SaveRequest | null>(null, { ownedWrite: true });

/** Opens the dialog and starts loading, in place of any save under way. */
export function openSave(r: SaveRequest) {
  // A new object each time, so the host mounts a fresh dialog even for the same request.
  setRequest({ ...r });
}

export function closeSave() {
  setRequest(null);
}

/** True while a save is open. What moves the route on a timer holds still, or the save closes. */
export const saving = () => request() !== null;

type View =
  | { at: 'loading' }
  | { at: 'ready'; refused: boolean }
  | { at: 'tooLarge' }
  | { at: 'failed'; name: string; reason: string };

function reasonText(e: unknown): string {
  if (e instanceof SaveError) {
    if (e.reason === 'not-media') return 'The server answered with a page, not the file. You may need to sign in again.';
    if (e.reason === 'http') {
      if (e.status === 401 || e.status === 403) return "You're signed out, or not allowed to read this file.";
      if (e.status === 404) return 'The file is no longer there.';
      return `The server answered ${e.status}.`;
    }
  }
  return 'The connection dropped.';
}

const sum = (items: SaveItem[]) => items.reduce((n, i) => n + i.size, 0);

const focus = (el: HTMLElement) => queueMicrotask(() => el.focus());

function SaveDialog(props: { request: SaveRequest }) {
  // One request for the life of the component.
  const { items, skipped = 0, download } = untrack(() => props.request);
  const one = items.length === 1;
  const limit = formatSize(MAX_SAVE_BYTES);

  const [view, setView] = createSignal<View>(overLimit(items) ? { at: 'tooLarge' } : { at: 'loading' }, {
    ownedWrite: true,
  });
  // `total` is 0 while the size is unknown.
  const [progress, setProgress] = createSignal({ index: 0, loaded: 0, total: sum(items) }, { ownedWrite: true });
  const [late, setLate] = createSignal(false, { ownedWrite: true });
  const [sharing, setSharing] = createSignal(false, { ownedWrite: true });

  const ctrl = new AbortController();
  const files: File[] = [];
  let bytes = 0;
  let pending = false;
  let saveButton: HTMLButtonElement | undefined;
  onCleanup(() => {
    ctrl.abort();
    files.length = 0;
  });

  // Nothing may be awaited before `shareFiles`: a tap only covers a share made in its own turn.
  // `auto` is the share that follows the load without a second tap.
  const share = (auto: boolean) => {
    if (pending) return;
    pending = true;
    setSharing(true);
    // A copy, since closing empties the array.
    void shareFiles([...files]).then((outcome) => {
      pending = false;
      // Cancelled while the sheet was up. A newer save may be open, so leave it alone.
      if (ctrl.signal.aborted) return;
      if (outcome === 'shared') return closeSave();
      setSharing(false);
      // An automatic share that is refused only means the tap had worn off.
      setView({ at: 'ready', refused: !auto && outcome !== 'dismissed' });
      // Disabling the button drops its focus.
      queueMicrotask(() => {
        if (document.activeElement === document.body) saveButton?.focus();
      });
    });
  };

  /** Loads what is not loaded yet, so trying again starts at the file that failed. */
  const load = async () => {
    setView({ at: 'loading' });
    while (files.length < items.length) {
      const index = files.length;
      const item = items[index];
      const rest = sum(items.slice(index + 1));
      const before = bytes;
      setProgress({ index, loaded: before, total: before + item.size + rest });
      try {
        const file = await loadFile(item, {
          signal: ctrl.signal,
          maxBytes: MAX_SAVE_BYTES - before,
          onProgress: (loaded, total) =>
            setProgress({ index, loaded: before + loaded, total: total ? before + total + rest : 0 }),
        });
        if (ctrl.signal.aborted) return;
        files.push(file);
        bytes += file.size;
      } catch (e) {
        if (ctrl.signal.aborted) return;
        if (e instanceof SaveError && e.reason === 'too-large') setView({ at: 'tooLarge' });
        else setView({ at: 'failed', name: item.name, reason: reasonText(e) });
        return;
      }
    }
    if (navigator.userActivation?.isActive === true) share(true);
    else setView({ at: 'ready', refused: false });
  };

  onSettled(() => {
    if (overLimit(items)) return;
    const timer = setTimeout(() => setLate(true), SHOW_DELAY_MS);
    void load();
    return () => clearTimeout(timer);
  });

  const downloadInstead = () => {
    closeSave();
    download();
  };

  const loadingTitle = one ? `Getting “${items[0].name}” ready…` : `Getting ${items.length} items ready…`;
  const percent = () => {
    const { loaded, total } = progress();
    return total ? Math.min(loaded / total, 1) * 100 : 0;
  };
  const status = () => {
    const { index, loaded, total } = progress();
    const size = total ? `${formatSize(Math.min(loaded, total))} of ${formatSize(total)}` : formatSize(loaded);
    return one ? size : `${index + 1} of ${items.length} · ${size}`;
  };
  const readyText = () => {
    const row = !one ? 'the Save option' : files[0]?.type.startsWith('video/') ? 'Save Video' : 'Save Image';
    return `Tap Save to Photos, then ${row} in the share sheet.`;
  };
  const tooLargeText = () => {
    // The listed sizes don't always say: the load may have found out.
    const listed = sum(items);
    if (one) {
      const is = listed > MAX_SAVE_BYTES ? `is ${formatSize(listed)}` : 'is too big';
      return `“${items[0].name}” ${is}. Save to Photos loads the whole file into memory first, so it stops at ${limit}.`;
    }
    const are = overLimit(items) ? formatSize(listed) : `over ${limit}`;
    return `These ${items.length} items are ${are}. Save to Photos takes up to ${MAX_SAVE_FILES} items and ${limit} at a time. Select fewer, or download them instead.`;
  };
  const failed = () => {
    const v = view();
    return v.at === 'failed' ? v : null;
  };
  const refused = () => {
    const v = view();
    return v.at === 'ready' && v.refused;
  };

  const Cancel = (p: { ref?: (el: HTMLButtonElement) => void }) => (
    <button type="button" class="btn" ref={p.ref} onClick={closeSave}>
      Cancel
    </button>
  );

  return (
    // A stray tap beside the dialog must not drop a long load.
    <Scrim onClose={closeSave} onOutside={() => {}}>
      <Show when={late() || view().at !== 'loading'} fallback={<span data-quiet />}>
        <Switch>
          <Match when={view().at === 'loading'}>
            <div class="dlg" role="dialog" aria-modal="true" aria-label={loadingTitle}>
              <h2>{loadingTitle}</h2>
              <div
                class={progress().total ? 'bar' : 'bar ind'}
                role="progressbar"
                aria-label="Loading"
                aria-valuemin="0"
                aria-valuemax={progress().total ? String(progress().total) : undefined}
                aria-valuenow={
                  progress().total ? String(Math.min(progress().loaded, progress().total)) : undefined
                }
              >
                <i style={{ width: progress().total ? `${percent()}%` : undefined }} />
              </div>
              <p class="save-line">{status()}</p>
              <Show when={skipped}>
                <p>
                  {skipped === 1 ? '1 selected entry is' : `${skipped.toLocaleString()} selected entries are`} left out:
                  folders, and file types Photos can't take.
                </p>
              </Show>
              <div class="acts">
                <Cancel ref={focus} />
              </div>
            </div>
          </Match>
          <Match when={view().at === 'ready'}>
            <div class="dlg" role="dialog" aria-modal="true" aria-label="Ready to save">
              <h2>Ready to save</h2>
              <p role="status">{readyText()}</p>
              <Show when={refused()}>
                <p class="save-err" role="alert">
                  The browser didn't open the share sheet.
                </p>
              </Show>
              <div class="acts">
                <Cancel />
                <Show when={refused()}>
                  <button type="button" class="btn" onClick={downloadInstead}>
                    Download instead
                  </button>
                </Show>
                <button
                  type="button"
                  class="btn pri"
                  ref={(el: HTMLButtonElement) => {
                    saveButton = el;
                    focus(el);
                  }}
                  disabled={sharing()}
                  onClick={() => share(false)}
                >
                  Save to Photos
                </button>
              </div>
            </div>
          </Match>
          <Match when={view().at === 'tooLarge'}>
            <div class="dlg" role="alertdialog" aria-modal="true" aria-label="Too large to save to Photos">
              <h2>Too large to save to Photos</h2>
              <p class="save-named">{tooLargeText()}</p>
              <div class="acts">
                <Cancel />
                <button type="button" class="btn pri" ref={focus} onClick={downloadInstead}>
                  Download instead
                </button>
              </div>
            </div>
          </Match>
          <Match when={failed()}>
            <div class="dlg" role="alertdialog" aria-modal="true" aria-label={`Couldn't load “${failed()?.name}”`}>
              <h2>Couldn't load “{failed()?.name}”</h2>
              <p>{failed()?.reason}</p>
              <div class="acts">
                <button type="button" class="btn" ref={focus} onClick={closeSave}>
                  Close
                </button>
                <button type="button" class="btn" onClick={() => void load()}>
                  Try again
                </button>
                <button type="button" class="btn" onClick={downloadInstead}>
                  Download instead
                </button>
              </div>
            </div>
          </Match>
        </Switch>
      </Show>
    </Scrim>
  );
}

/** Rendered once, by the app. Closed by a move to another folder, file or archive entry. */
export function SaveHost() {
  createEffect(
    () => `${mode()}\n${path()}\n${entry()}`,
    (_, prev) => {
      if (prev !== undefined) closeSave();
    },
  );
  onCleanup(closeSave);
  return (
    <Show when={request()} keyed>
      {(r) => <SaveDialog request={r} />}
    </Show>
  );
}
