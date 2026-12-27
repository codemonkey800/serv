// A Duplicate while it runs, and the report of a Duplicate or Copy to… that didn't copy everything.
// Composed like BatchProgress: modal from the start, shown once the copy has run a while.
import { For, Show } from '@solidjs/web';
import { createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { isAbort } from '../api/error';
import type { CopyResult } from '../api/types';
import { KindIcon } from '../lib/icons';
import { toast } from '../lib/toast';
import { PROGRESS_DELAY_MS } from './BatchProgress';
import { errorText, Scrim } from './Dialogs';
import { guessKind } from './names';

export interface CopyJob {
  verb: 'duplicate' | 'copy';
  /** The name of what is copied. */
  name: string;
  isDir: boolean;
  /** The folder the copy goes into. */
  dest: string;
  /** Does the work, the refresh and the selection included. Resolved already for a finished Copy to…. */
  run: (signal: AbortSignal) => Promise<CopyResult>;
}

/**
 * What a stopped copy says: the request was cut, so nothing tells how far it got. The server never
 * leaves part of a file, so only a folder can be there in part.
 */
export const stoppedText = (name: string, dest: string, isDir: boolean) =>
  isDir ? `Stopped. Part of “${name}” may have been copied to ${dest}.` : `Stopped copying “${name}” to ${dest}.`;

function reportTitle(name: string, failed: number): string {
  if (!failed) return `Copied “${name}” only in part`;
  return `Copied “${name}”, but ${failed === 1 ? "1 item inside it wasn't" : `${failed.toLocaleString()} items inside it weren't`}`;
}

export function CopyProgress(props: { job: CopyJob; onClose: () => void }) {
  // One job for the life of the component.
  const job = untrack(() => props.job);
  const [late, setLate] = createSignal(false, { ownedWrite: true });
  const [stopping, setStopping] = createSignal(false, { ownedWrite: true });
  const [report, setReport] = createSignal<CopyResult | null>(null, { ownedWrite: true });
  const [failure, setFailure] = createSignal<string | null>(null, { ownedWrite: true });
  const ctrl = new AbortController();
  onCleanup(() => ctrl.abort());

  onSettled(() => {
    const timer = setTimeout(() => setLate(true), PROGRESS_DELAY_MS);
    job.run(ctrl.signal).then(
      (result) => {
        clearTimeout(timer);
        if (result.failed.length || result.stopped) return void setReport(result);
        toast(job.verb === 'duplicate' ? `Duplicated as “${result.entry.name}”` : `Copied “${job.name}” to ${job.dest}`);
        props.onClose();
      },
      (x) => {
        clearTimeout(timer);
        if (!isAbort(x)) return void setFailure(errorText(x));
        toast(stoppedText(job.name, job.dest, job.isDir));
        props.onClose();
      },
    );
    return () => clearTimeout(timer);
  });

  const done = () => !!report() || failure() !== null;
  const running = () => `Duplicating “${job.name}”…`;
  const stop = () => {
    setStopping(true);
    ctrl.abort();
  };
  const focus = (el: HTMLElement) => queueMicrotask(() => el.focus());
  const closeButton = () => (
    <div class="acts">
      <button class="btn" type="button" ref={focus} onClick={() => props.onClose()}>
        Close
      </button>
    </div>
  );

  return (
    <Scrim onClose={() => done() && props.onClose()}>
      <Show when={report()}>
        {(r) => (
          <div class="dlg" role="alertdialog" aria-modal="true" aria-label={reportTitle(job.name, r().failed.length)}>
            <h2>{reportTitle(job.name, r().failed.length)}</h2>
            <Show when={r().failed.length}>
              <div class="dl-list dl-fails" tabindex="0">
                <For each={r().failed}>
                  {(f) => (
                    <div>
                      <KindIcon kind={f.isDir ? 'directory' : guessKind(f.path)} />
                      <span>
                        <span class="dl-path">{f.path}</span>
                        <small>{f.message}</small>
                      </span>
                    </div>
                  )}
                </For>
              </div>
            </Show>
            <Show when={r().stopped}>
              <p>The copy stopped early, so more may be missing.</p>
            </Show>
            {closeButton()}
          </div>
        )}
      </Show>
      <Show when={failure() !== null}>
        <div class="dlg" role="alertdialog" aria-modal="true" aria-label={`Couldn't duplicate “${job.name}”`}>
          <h2>Couldn't duplicate “{job.name}”</h2>
          <p>{failure()}</p>
          {closeButton()}
        </div>
      </Show>
      <Show when={!done()}>
        <Show when={late() && job.verb === 'duplicate'} fallback={<span data-quiet />}>
          <div class="dlg" role="dialog" aria-modal="true" aria-label={running()}>
            <h2>{running()}</h2>
            <div class="bar ind" role="progressbar" aria-label="Duplicating">
              <i />
            </div>
            <div class="acts">
              <button class="btn" type="button" ref={focus} disabled={stopping()} onClick={stop}>
                {stopping() ? 'Stopping…' : 'Stop'}
              </button>
            </div>
          </div>
        </Show>
      </Show>
    </Scrim>
  );
}
