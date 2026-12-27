// The bar that takes the filter row's place while two or more entries are selected: how many, how
// big, a button per batch action, and clear.
import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup } from 'solid-js';
import type { Entry, Op } from '../api/types';
import { useDismiss } from '../lib/dismiss';
import { formatSize } from '../lib/format';
import { Icon } from '../lib/icons';
import { batchActions, type BatchAction, type BatchContext } from './batch';
import { clearPicked } from './selection';
import { ab } from './shared';
import { sizes } from './sizes';

/**
 * Each size request walks a tree on the server, so past this many selected folders the bar asks for
 * none and shows the files' sum as a lower bound.
 */
const MAX_SIZED_FOLDERS = 50;

/** One action's button. An action with choices opens a popover of them. */
function ActionButton(props: { action: BatchAction; run: (choice?: string) => void }) {
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  useDismiss(open, () => root, close);

  return (
    <div class="pop" ref={(el) => (root = el)}>
      <button
        type="button"
        ref={(el) => (trigger = el)}
        class={props.action.danger ? 'btn dng' : 'ibtn lbl'}
        data-action={props.action.id}
        aria-haspopup={props.action.choices ? 'menu' : undefined}
        aria-expanded={props.action.choices ? ab(open()) : undefined}
        aria-label={props.action.label}
        title={props.action.kbd ? `${props.action.label} (${props.action.kbd})` : props.action.label}
        onClick={() => (props.action.choices ? setOpen(!open()) : props.run())}
      >
        <Icon name={props.action.icon} />
        <span class="hide-sm">{props.action.label}</span>
      </button>
      <Show when={open() && props.action.choices}>
        {(choices) => (
          <div class="menu" role="menu" aria-label={props.action.label}>
            <div class="mhead">{props.action.label}</div>
            <For each={choices()}>
              {(c) => (
                <button
                  type="button"
                  class="mi"
                  role="menuitem"
                  data-choice={c.id}
                  onClick={() => {
                    close(true);
                    props.run(c.id);
                  }}
                >
                  {c.label}
                  <small>{c.hint}</small>
                </button>
              )}
            </For>
          </div>
        )}
      </Show>
    </div>
  );
}

export function SelectionBar(props: { dir: string; entries: Entry[]; can: readonly Op[] }) {
  const ctx = (): BatchContext => ({ dir: props.dir, entries: props.entries, can: props.can });
  const actions = createMemo(() => batchActions(ctx()));

  // ---- size ----
  const folders = createMemo(() => props.entries.filter((e) => e.isDir).map((e) => e.path));
  const sized = createMemo(() => (folders().length > MAX_SIZED_FOLDERS ? [] : folders()));
  // Only the folders that come and go are asked for or released, so changing the selection doesn't
  // abort the requests already running.
  const wanted = new Map<string, () => void>();
  createEffect(sized, (paths) => {
    const now = new Set(paths);
    for (const [p, release] of wanted) {
      if (now.has(p)) continue;
      release();
      wanted.delete(p);
    }
    for (const p of now) if (!wanted.has(p)) wanted.set(p, sizes.want(p));
  });
  onCleanup(() => {
    for (const release of wanted.values()) release();
    wanted.clear();
  });
  const size = createMemo(() => {
    let bytes = props.entries.reduce((n, e) => n + (e.isDir ? 0 : e.size), 0);
    // True while the sum is only a lower bound: a folder is unasked, pending, failed or cut short.
    let atLeast = folders().length > sized().length;
    for (const p of sized()) {
      const r = sizes.get(p);
      bytes += r?.bytes ?? 0;
      if (!r || r.partial) atLeast = true;
    }
    return (atLeast ? '≥ ' : '') + formatSize(bytes);
  });

  return (
    <div class="hdr-sub selbar" role="toolbar" aria-label="Selection">
      <div class="summary">
        <b>{props.entries.length.toLocaleString()} selected</b>
        &nbsp;· {size()}
      </div>
      <div class="sel-acts">
        <For each={actions()} keyed={(a) => a.id}>
          {(a) => <ActionButton action={a()} run={(choice) => a().run(ctx(), choice)} />}
        </For>
      </div>
      <button type="button" class="ibtn sel-clear" aria-label="Clear selection" title="Clear selection" onClick={clearPicked}>
        <Icon name="close" />
      </button>
    </div>
  );
}
