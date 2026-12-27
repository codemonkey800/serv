// What the code, text and Markdown viewers share to add Edit mode: the Edit button, the `E` key and
// the lazy editor that takes the viewer's place while editing.
import { Loading, Show } from '@solidjs/web';
import { createEffect, createSignal, lazy, untrack } from 'solid-js';
import type { Entry } from '../../api/types';
import { formatSize } from '../../lib/format';
import { Icon } from '../../lib/icons';
import { useShortcut } from '../../lib/keys';
import type { ViewerProps } from '../types';

// Loaded on first use, so read-only visitors never pay for it.
const Editor = lazy(() => import('./index'));

/** The folder a file is in, as the `path` the edit route takes. */
export function dirOf(path: string): string {
  return path.slice(0, path.lastIndexOf('/') + 1) || '/';
}

// An Edit asked for from outside the viewer, for the file it is about to open. Never in the URL, so a
// shared link can't open an editor.
const [pendingEdit, setPendingEdit] = createSignal<string | null>(null, { ownedWrite: true });

/** Has the viewer of the file at `path` open in the editor, once, as soon as it may be edited. */
export function requestEdit(path: string) {
  setPendingEdit(path);
}

/** Forgets a pending request, unless it is for the file at `keep`. */
export function dropEditRequest(keep?: string) {
  if (untrack(pendingEdit) !== keep) setPendingEdit(null);
}

/** What a viewer tells the editor. All are read once, when Edit opens, while the viewer still has layout. */
export interface EditModeOpts {
  /** The 1-based source line at the top of the viewer. Default 1. */
  topLine?: () => number;
  /** The grammar to highlight with, or null for the plain editor. Default none. */
  lang?: () => string | null;
  /** Soft wrap. Default on, except for code. */
  wrap?: () => boolean;
  /** The viewer's highlighted lines, shown until the editor's own tokenizing catches up. Default none. */
  seed?: () => { text: string; lines: string[] } | null;
}

/**
 * Edit mode for a viewer. `onText` takes the text on disk after each save, so the viewer shows it
 * without fetching the file again. Render `body()` next to the viewer's own content, hide that
 * content while `editing()`, and put `button()` in the toolbar.
 */
export function createEditMode(
  props: ViewerProps,
  onText: (text: string, saved: Entry) => void,
  opts: EditModeOpts = {},
) {
  const [editing, setEditing] = createSignal(false, { ownedWrite: true });
  // The line the editor opens at. The hidden viewer has no layout, so it is read before `setEditing`.
  let openLine = 1;
  let openLang: string | null = null;
  let openWrap = props.entry.kind !== 'code';
  let openSeed: { text: string; lines: string[] } | null = null;

  const tooBig = () => !!props.edit && props.entry.size > props.edit.maxBytes;
  const enter = () => {
    // Already editing: a second E must not re-read the (now hidden) viewer or move the caret.
    if (!props.edit || tooBig() || untrack(editing)) return;
    openLine = opts.topLine?.() ?? 1;
    openLang = opts.lang?.() ?? null;
    openWrap = opts.wrap?.() ?? props.entry.kind !== 'code';
    openSeed = opts.seed?.() ?? null;
    setEditing(true);
  };
  useShortcut('e', enter, { scope: 'viewer' });

  // `edit` arrives after the folder's listing and the server's limits, so this waits for it.
  createEffect(
    () => (pendingEdit() === props.entry.path && !!props.edit ? props.entry.path : null),
    (wanted) => {
      if (wanted === null) return;
      setPendingEdit(null);
      untrack(enter);
    },
  );

  // The file may stop being editable under the editor, for example on a step to another file.
  createEffect(
    () => editing() && !props.edit,
    (gone) => {
      if (gone) setEditing(false);
    },
  );

  // Files of one kind share this component, so a step to the next file (or a browser Back) keeps it
  // mounted. The editor holds the old file's text and ETag, so any change of path closes it: the
  // text it holds can then never be saved over another file.
  let editedPath = untrack(() => props.entry.path);
  createEffect(
    () => props.entry.path,
    (p) => {
      if (p === editedPath) return;
      editedPath = p;
      setEditing(false);
    },
  );

  const button = () => (
    <Show when={props.edit}>
      <button
        class="ibtn lbl"
        data-action="edit"
        aria-label="Edit file"
        title={tooBig() ? `Files over ${formatSize(props.edit?.maxBytes ?? 0)} are read-only here.` : 'Edit (E)'}
        disabled={tooBig()}
        onClick={enter}
      >
        <Icon name="pencil" />
        <span class="hide-sm">Edit</span>
      </button>
    </Show>
  );

  const body = () => (
    <Show when={editing() && props.edit}>
      {(now) => {
        // Taken once: the editor's cleanup reports "clean" after the Show has let go of its value.
        const edit = untrack(now);
        const line = openLine;
        const lang = openLang;
        const wrap = openWrap;
        const seed = openSeed;
        return (
          <Loading fallback={<div class="vload" aria-busy="true" />}>
            <Editor
              entry={props.entry}
              dir={dirOf(props.entry.path)}
              maxBytes={edit.maxBytes}
              wrap={wrap}
              line={line}
              lang={lang}
              seed={seed}
              onSaved={(saved, text) => {
                onText(text, saved);
                edit.onSaved(saved);
              }}
              onExit={() => setEditing(false)}
              onDirty={(d) => edit.setDirty(d)}
            />
          </Loading>
        );
      }}
    </Show>
  );

  return { editing, button, body };
}
