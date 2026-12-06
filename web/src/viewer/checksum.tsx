import { Show } from '@solidjs/web';
import { createEffect, createSignal, onCleanup } from 'solid-js';
import { fileHash } from '../api/client';
import { isAbort } from '../api/error';
import type { Entry } from '../api/types';
import { Icon } from '../lib/icons';
import { toast } from '../lib/toast';
import { copyText } from '../share';
import { IconHash } from './icons';

/** A top-bar button that opens a popover with the file's SHA-256 and a Copy button. */
export function Checksum(props: { entry: Entry }) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  const [failed, setFailed] = createSignal(false, { ownedWrite: true });
  // The finished digest for the file being viewed. It lives only as long as this component, so a
  // reopened viewer asks the server again (which re-stats the file) instead of trusting an old answer.
  const [result, setResult] = createSignal<{ path: string; digest: string } | null>(null, {
    ownedWrite: true,
  });
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;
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
    if (refocus) trigger?.focus();
  };
  const toggle = () => {
    const next = !open();
    setOpen(next);
    if (next && !digest() && !busy()) start();
  };

  const copy = async () => {
    const d = digest();
    if (!d) return;
    if (await copyText(d)) toast('Checksum copied');
    else toast('Could not copy the checksum', { kind: 'error' });
  };

  const onDocPointer = (e: PointerEvent) => {
    if (open() && root && !root.contains(e.target as Node)) close();
  };
  const onDocKey = (e: KeyboardEvent) => {
    if (open() && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  };
  // Presses inside an iframe (the HTML viewer) never reach this document, but they blur the window.
  const onBlur = () => {
    if (open()) close();
  };
  document.addEventListener('pointerdown', onDocPointer);
  window.addEventListener('blur', onBlur);
  document.addEventListener('keydown', onDocKey, true);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onDocPointer);
    window.removeEventListener('blur', onBlur);
    document.removeEventListener('keydown', onDocKey, true);
  });

  return (
    <div class="pop" ref={root}>
      <button
        ref={trigger}
        class="ibtn"
        aria-haspopup="dialog"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label="Checksum"
        title="SHA-256 checksum"
        data-action="checksum"
        onClick={toggle}
      >
        <IconHash />
      </button>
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
