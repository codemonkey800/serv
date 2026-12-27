import { Show } from '@solidjs/web';
import { createEffect, createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { fileHash } from '../api/client';
import { isAbort } from '../api/error';
import type { Entry } from '../api/types';
import { useDismiss, type PopHandle } from '../lib/dismiss';
import { Icon } from '../lib/icons';
import { toast } from '../lib/toast';
import { copyText } from '../share';

/**
 * The request for a file's SHA-256 and where it stands. It lives as long as the component that makes
 * it, which also ends a request still running, so a later one asks the server again (which re-stats
 * the file) instead of trusting an old answer.
 */
function createDigest(entry: () => Entry) {
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  const [failed, setFailed] = createSignal(false, { ownedWrite: true });
  const [result, setResult] = createSignal<{ path: string; digest: string } | null>(null, {
    ownedWrite: true,
  });
  let ctrl: AbortController | undefined;

  const digest = () => {
    const r = result();
    return r && r.path === entry().path ? r.digest : null;
  };

  const start = () => {
    const path = entry().path;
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
  const abort = () => {
    ctrl?.abort();
    ctrl = undefined;
  };
  onCleanup(abort);

  return {
    digest,
    failed,
    start,
    /** Asks, unless the answer is here or on its way. */
    ensure: () => {
      if (!digest() && !busy()) start();
    },
    reset: () => {
      abort();
      setBusy(false);
      setFailed(false);
      setResult(null);
    },
  };
}

/**
 * The digest of `entry`, as it is computed, with a Copy button once it is here. By itself it asks on
 * mount and stops when it unmounts. A caller that keeps the answer for longer passes its `digest`.
 */
export function ChecksumBody(props: { entry: Entry; digest?: ReturnType<typeof createDigest> }) {
  const given = untrack(() => props.digest);
  const sum = given ?? createDigest(() => props.entry);
  if (!given) onSettled(() => sum.ensure());

  const copy = async () => {
    const d = sum.digest();
    if (!d) return;
    if (await copyText(d)) toast('Checksum copied');
    else toast('Could not copy the checksum', { kind: 'error' });
  };

  return (
    <Show
      when={sum.digest()}
      fallback={
        <Show when={sum.failed()} fallback={<p aria-busy="true">Computing… Large files take a while.</p>}>
          <p>Couldn't compute the checksum.</p>
          <div>
            <button type="button" class="btn" onClick={sum.start}>
              Try again
            </button>
          </div>
        </Show>
      }
    >
      <div class="lnk">
        <input
          readonly
          value={sum.digest() ?? ''}
          aria-label="SHA-256"
          onFocus={(e) => e.currentTarget.select()}
        />
        <button type="button" class="btn pri" onClick={copy}>
          <Icon name="copy" />
          Copy
        </button>
      </div>
    </Show>
  );
}

/**
 * A popover with the file's SHA-256 and a Copy button. It has no button of its own: the viewer's
 * `⋯` menu opens it through `handle`.
 */
export function Checksum(props: { entry: Entry; handle: (h: PopHandle) => void }) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  // Held here, so closing the popover neither forgets the digest nor stops the request.
  const sum = createDigest(() => props.entry);
  let root: HTMLDivElement | undefined;
  let opener: HTMLElement | undefined;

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
      setOpen(false);
      sum.reset();
    },
  );

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) opener?.focus();
  };
  const toggle = (from?: HTMLElement) => {
    opener = from;
    const next = !open();
    setOpen(next);
    if (next) sum.ensure();
  };
  untrack(() => props.handle)({ toggle });

  useDismiss(open, () => root, close);

  return (
    <div class="cksum-w" ref={root}>
      <Show when={open()}>
        <div class="menu cksum" role="dialog" aria-label="SHA-256 checksum">
          <h3>SHA-256</h3>
          <ChecksumBody entry={props.entry} digest={sum} />
        </div>
      </Show>
    </div>
  );
}
