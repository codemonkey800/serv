import { For, Show } from '@solidjs/web';
import { createEffect, createSignal } from 'solid-js';
import type { Entry } from '../api/types';
import { Account, ThemeToggle } from '../app/chrome';
import { kindLabel } from '../browser/order';
import { useDismiss, type PopHandle } from '../lib/dismiss';
import { formatRelativeTime, formatSize } from '../lib/format';
import { Icon } from '../lib/icons';
import { openSearch } from '../search';
import type { ViewerAction } from '../viewers/types';
import { Checksum } from './checksum';
import { IconExt, IconHash, IconMore } from './icons';

/** A viewer hands over one icon node, and the bar has it, so the menu shows a copy. */
const copyIcon = (icon: ViewerAction['icon']) => (icon instanceof Node ? icon.cloneNode(true) : icon);

/**
 * The viewer header's `⋯`. Rows marked `narrow` repeat buttons the bar shows when it has the room;
 * CSS shows them only at the width that hides those buttons.
 */
export function MoreMenu(props: {
  entry: Entry;
  /** URL of the file's bytes. */
  src: string;
  download: string;
  /** Save to Photos. Absent where the file can't go to the share sheet. */
  save?: () => void;
  actions: ViewerAction[];
  /** False in single-file mode, which has no folder to search. */
  search: boolean;
  /** False where there is nothing to step through. */
  stepping: boolean;
  sameType: boolean;
  setSameType: (on: boolean) => void;
  /** False for an archive entry, which the server can't hash. */
  checksum: boolean;
  onShare: (from?: HTMLElement) => void;
}) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  let sum: PopHandle | undefined;

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  useDismiss(open, () => root, close);
  createEffect(
    () => props.entry.path,
    () => {
      setOpen(false);
    },
  );
  /** Closes the menu, puts focus back on `⋯`, then runs `fn`: what it opens returns focus there. */
  const pick = (fn: () => void) => () => {
    close(true);
    fn();
  };

  return (
    <div class="pop" ref={root}>
      <button
        ref={trigger}
        class="ibtn vmore"
        aria-haspopup="dialog"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label="More"
        title="More"
        onClick={() => setOpen(!open())}
      >
        <IconMore />
      </button>
      <Show when={open()}>
        <div class="menu vmenu" role="dialog" aria-label="More">
          <div class="narrow" data-narrow>
            <Show when={props.search}>
              <button class="mi" onClick={pick(openSearch)}>
                <Icon name="search" />
                Search this folder
              </button>
            </Show>
            <button class="mi" onClick={pick(() => props.onShare(trigger))}>
              <Icon name="share" />
              Share
            </button>
            <a class="mi" href={props.download} download={props.entry.name} onClick={() => close(true)}>
              <Icon name="download" />
              Download
            </a>
            <Show when={props.save}>
              <button class="mi" data-item="save-photos" onClick={pick(() => props.save?.())}>
                <Icon name="savephoto" />
                Save to Photos
              </button>
            </Show>
            <For each={props.actions}>
              {(a) => (
                <button
                  class="mi"
                  aria-pressed={a.active === undefined ? undefined : a.active ? 'true' : 'false'}
                  data-item={a.id}
                  onClick={pick(() => a.run())}
                >
                  {copyIcon(a.icon) ?? <Icon name="eye" />}
                  {a.label}
                  <Show when={a.active}>
                    <Icon name="check" class="ck" />
                  </Show>
                </button>
              )}
            </For>
            <div class="msep" />
          </div>
          <Show when={props.stepping}>
            <button
              class="mi sw"
              role="switch"
              aria-checked={props.sameType ? 'true' : 'false'}
              title="Only step through files of this type"
              onClick={() => props.setSameType(!props.sameType)}
            >
              <Icon name="list" />
              <span>Same type only</span>
              <i />
            </button>
          </Show>
          <Show when={props.checksum}>
            <button class="mi" data-action="checksum" onClick={pick(() => sum?.toggle(trigger))}>
              <IconHash />
              Checksum
            </button>
          </Show>
          <a class="mi" href={props.src} target="_blank" rel="noopener" onClick={() => close(true)}>
            <IconExt />
            Open raw file
          </a>
          <div class="msep" />
          <ThemeToggle item />
          <Account item />
          <div class="msep" />
          <dl class="vinfo" aria-label="File details">
            <dt>Name</dt>
            <dd>{props.entry.name}</dd>
            <Show when={props.entry.size > 0}>
              <dt>Size</dt>
              <dd data-size>{formatSize(props.entry.size)}</dd>
            </Show>
            <dt>Type</dt>
            <dd>{kindLabel(props.entry)}</dd>
            <Show when={props.entry.mtime > 0}>
              <dt>Modified</dt>
              <dd>{formatRelativeTime(props.entry.mtime)}</dd>
            </Show>
          </dl>
        </div>
      </Show>
      <Show when={props.checksum}>
        <Checksum entry={props.entry} handle={(h) => (sum = h)} />
      </Show>
    </div>
  );
}
