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

/**
 * Edit mode for a viewer. `onText` takes the text on disk after each save, so the viewer shows it
 * without fetching the file again. Render `body()` next to the viewer's own content, hide that
 * content while `editing()`, and put `button()` in the toolbar.
 */
export function createEditMode(
  props: ViewerProps,
  onText: (text: string, saved: Entry) => void,
  /** The 1-based source line at the top of the viewer. Read when Edit opens, while the viewer still has layout. */
  topLine?: () => number,
) {
  const [editing, setEditing] = createSignal(false, { ownedWrite: true });
  // The line the editor opens at. The hidden viewer has no layout, so it is read before `setEditing`.
  let openLine = 1;

  const tooBig = () => !!props.edit && props.entry.size > props.edit.maxBytes;
  const enter = () => {
    // Already editing: a second E must not re-read the (now hidden) viewer or move the caret.
    if (!props.edit || tooBig() || untrack(editing)) return;
    openLine = topLine?.() ?? 1;
    setEditing(true);
  };
  useShortcut('e', enter, { scope: 'viewer' });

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
        return (
          <Loading fallback={<div class="vload" aria-busy="true" />}>
            <Editor
              entry={props.entry}
              dir={dirOf(props.entry.path)}
              maxBytes={edit.maxBytes}
              wrap={props.entry.kind !== 'code'}
              line={line}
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
