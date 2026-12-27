// A batch delete or move while it runs, and its report when some entries didn't go. Composed from
// the dialog frame, the delete dialog's item list and the upload queue's bar. It is modal from the
// start, so the folder and the selection hold still, and shows itself once the batch has run a while.
import { For, Show } from '@solidjs/web';
import { createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import type { Entry } from '../api/types';
import { KindIcon } from '../lib/icons';
import { toast } from '../lib/toast';
import type { BatchOptions, BatchResult } from './batch';
import { errorText, Scrim } from './Dialogs';

/** A batch that takes less than this shows no progress dialog. */
export const PROGRESS_DELAY_MS = 400;

export interface Batch {
  verb: 'delete' | 'move';
  total: number;
  /** Does the work, the refresh and the selection included. */
  run: (opts: BatchOptions) => Promise<BatchResult<Entry>[]>;
  /** The toast after a full success. */
  success: string;
  /**
   * Whether any of these entries, which didn't go, is still selected. None is when the folder has
   * changed since, or when they have all left it.
   */
  kept: (paths: ReadonlySet<string>) => boolean;
}

const WORDS = {
  delete: { doing: 'Deleting', done: 'Deleted' },
  move: { doing: 'Moving', done: 'Moved' },
};

export function BatchProgress(props: { batch: Batch; onClose: () => void }) {
  // One batch for the life of the component.
  const batch = untrack(() => props.batch);
  const words = WORDS[batch.verb];
  const count = batch.total.toLocaleString();
  const [done, setDone] = createSignal(0, { ownedWrite: true });
  const [late, setLate] = createSignal(false, { ownedWrite: true });
  const [stopping, setStopping] = createSignal(false, { ownedWrite: true });
  const [report, setReport] = createSignal<{ failed: BatchResult<Entry>[]; skipped: number; moved: number; kept: boolean } | null>(
    null,
    { ownedWrite: true },
  );
  const ctrl = new AbortController();
  // Unmounted mid-run, nothing new starts.
  onCleanup(() => ctrl.abort());

  onSettled(() => {
    const timer = setTimeout(() => setLate(true), PROGRESS_DELAY_MS);
    batch.run({ signal: ctrl.signal, onProgress: setDone }).then(
      (results) => {
        clearTimeout(timer);
        const failed = results.filter((r) => r.status === 'failed');
        const skipped = results.filter((r) => r.status === 'skipped').length;
        if (!failed.length && !skipped) {
          toast(batch.success);
          props.onClose();
          return;
        }
        const left = new Set(results.filter((r) => r.status !== 'ok').map((r) => r.item.path));
        setReport({ failed, skipped, moved: batch.total - failed.length - skipped, kept: batch.kept(left) });
      },
      (x) => {
        clearTimeout(timer);
        toast(errorText(x), { kind: 'error' });
        props.onClose();
      },
    );
    return () => clearTimeout(timer);
  });

  const title = () => {
    const r = report();
    return r ? `${words.done} ${r.moved.toLocaleString()} of ${count}` : `${words.doing} ${done().toLocaleString()} of ${count}…`;
  };
  const stop = () => {
    setStopping(true);
    ctrl.abort();
  };
  const close = () => report() && props.onClose();
  const focus = (el: HTMLElement) => queueMicrotask(() => el.focus());

  return (
    <Scrim onClose={close}>
      <Show when={report()} fallback={
        <Show when={late()} fallback={<span data-quiet />}>
          <div class="dlg" role="dialog" aria-modal="true" aria-label={title()}>
            <h2>{title()}</h2>
            <div class="bar" role="progressbar" aria-label={words.doing} aria-valuemin="0" aria-valuemax={String(batch.total)} aria-valuenow={String(done())}>
              <i style={{ width: `${(done() / batch.total) * 100}%` }} />
            </div>
            <div class="acts">
              <button class="btn" type="button" ref={focus} disabled={stopping()} onClick={stop}>
                {stopping() ? 'Stopping…' : 'Stop'}
              </button>
            </div>
          </div>
        </Show>
      }>
        {(r) => (
          <div class="dlg" role="alertdialog" aria-modal="true" aria-label={title()}>
            <h2>{title()}</h2>
            <Show when={r().failed.length}>
              <div class="dl-list dl-fails" tabindex="0">
                <For each={r().failed}>
                  {(f) => (
                    <div>
                      <KindIcon kind={f.item.isDir ? 'directory' : f.item.kind} />
                      <span>
                        <span class="dl-nm">{f.item.name}</span>
                        <small>{errorText(f.error)}</small>
                      </span>
                    </div>
                  )}
                </For>
              </div>
            </Show>
            <Show when={r().skipped}>
              <p>{r().skipped.toLocaleString()} not run</p>
            </Show>
            <Show when={r().kept}>
              <p>
                {r().failed.length + r().skipped === 1 ? 'It is still selected.' : 'They are still selected.'}
              </p>
            </Show>
            <div class="acts">
              <button class="btn" type="button" ref={focus} onClick={() => props.onClose()}>
                Close
              </button>
            </div>
          </div>
        )}
      </Show>
    </Scrim>
  );
}
