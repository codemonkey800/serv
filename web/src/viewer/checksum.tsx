import { Show } from '@solidjs/web';
import { createEffect, createSignal, onCleanup, untrack } from 'solid-js';
import { fileHash } from '../api/client';
import { isAbort } from '../api/error';
import type { Entry } from '../api/types';
import { useDismiss, type PopHandle } from '../lib/dismiss';
import { Icon } from '../lib/icons';
import { toast } from '../lib/toast';
import { copyText } from '../share';

/**
 * A popover with the file's SHA-256 and a Copy button. It has no button of its own: the viewer's
 * `⋯` menu opens it through `handle`.
 */
export function Checksum(props: { entry: Entry; handle: (h: PopHandle) => void }) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  const [failed, setFailed] = createSignal(false, { ownedWrite: true });
  // The finished digest for the file being viewed. It lives only as long as this component, so a
  // reopened viewer asks the server again (which re-stats the file) instead of trusting an old answer.
  const [result, setResult] = createSignal<{ path: string; digest: string } | null>(null, {
    ownedWrite: true,
  });
  let root: HTMLDivElement | undefined;
  let opener: HTMLElement | undefined;
  let ctrl: AbortController | undefined;

  const digest = () => {
    const r = result();
    return r && r.path === props.entry.path ? r.digest : null;
  };

  const start = () => {
    const path = props.entry.path;
    ctrl?.abort();
    const mine = new AbortController();
    ctrl = mine;
    setFailed(false);
    setBusy(true);
    fileHash(path, mine.signal).then(
      (d) => {
        if (mine.signal.aborted) return;
        setResult({ path, digest: d });
        setBusy(false);
      },
      (e) => {
        if (isAbort(e) || mine.signal.aborted) return;
        setFailed(true);
        setBusy(false);
      },
    );
  };

  // The request belongs to the viewed file: a different file, or the viewer closing, ends it. A new
  // entry object for the same path (the folder listing landing after a deep link) changes nothing.
  let lastPath: string | undefined;
  createEffect(
    () => props.entry.path,
    (path) => {
      if (path === lastPath) return;
      const first = lastPath === undefined;
      lastPath = path;
      if (first) return;
      ctrl?.abort();
      ctrl = undefined;
      setOpen(false);
      setBusy(false);
      setFailed(false);
      setResult(null);
    },
  );
  onCleanup(() => {
    ctrl?.abort();
    ctrl = undefined;
  });

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) opener?.focus();
  };
  const toggle = (from?: HTMLElement) => {
    opener = from;
    const next = !open();
    setOpen(next);
    if (next && !digest() && !busy()) start();
  };
  untrack(() => props.handle)({ toggle });

  const copy = async () => {
    const d = digest();
    if (!d) return;
    if (await copyText(d)) toast('Checksum copied');
    else toast('Could not copy the checksum', { kind: 'error' });
  };

  useDismiss(open, () => root, close);

  return (
    <div class="cksum-w" ref={root}>
      <Show when={open()}>
        <div class="menu cksum" role="dialog" aria-label="SHA-256 checksum">
          <h3>SHA-256</h3>
          <Show
            when={digest()}
            fallback={
              <Show
                when={failed()}
                fallback={<p aria-busy="true">Computing… Large files take a while.</p>}
              >
                <p>Couldn't compute the checksum.</p>
                <div>
                  <button class="btn" onClick={start}>
                    Try again
                  </button>
                </div>
              </Show>
            }
          >
            <div class="lnk">
              <input
                readonly
                value={digest() ?? ''}
                aria-label="SHA-256"
                onFocus={(e) => e.currentTarget.select()}
              />
              <button class="btn pri" onClick={copy}>
                <Icon name="copy" />
                Copy
              </button>
            </div>
          </Show>
        </div>
      </Show>
    </div>
  );
}
