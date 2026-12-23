// Write mode: drag-and-drop, picker and camera uploads, pastes, new folder, rename, move and delete. Mounted only when
// the server has a write operation on; each action also needs its operation in the folder's `can`. It plugs into the browser through its hooks.
import { Portal, Show } from '@solidjs/web';
import type { JSX } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { invalidate } from '../api/cache';
import { isApiError } from '../api/error';
import { currentInfo, refreshInfo } from '../api/info';
import type { Entry, OnConflict } from '../api/types';
import { browseUrl, mode, navigate, viewUrl } from '../app/router';
import { browserHandle, setRowSlot, type BrowserHandle } from '../browser/hooks';
import { Icon } from '../lib/icons';
import { useShortcut } from '../lib/keys';
import { toast } from '../lib/toast';
import { ConflictDialog, DeleteDialog, errorText, NewFolderDialog, RenameDialog } from './Dialogs';
import { MoveDialog } from './MoveDialog';
import { dragTarget, MoveDrag } from './MoveDrag';
import { filesFromDrop, filesFromInput, type PickedFile } from './drop';
import { nameError, stemLength, touchedDirs } from './names';
import { NewFileDialog } from './NewFileDialog';
import { createFile } from './newfile';
import { NewPasteDialog } from './PasteDialog';
import { savePaste } from './paste';
import { createFolder, deleteEntry, moveEntry, renameEntry } from './ops';
import { QueuePanel } from './Queue';
import { UploadButton } from './UploadButton';
import { UploadQueue, type Sender, type UploadItem } from './uploads';
import './write.css';

export { UploadQueue, xhrSend, uploadUrl, tooLargeMessage } from './uploads';
export { filesFromDrop, filesFromInput, walkEntry } from './drop';
export { nameError } from './names';

type Dialog =
  | { type: 'mkdir' }
  | { type: 'newfile'; dir: string }
  | { type: 'paste'; dir: string }
  | { type: 'rename'; entry: Entry }
  | { type: 'move'; entry: Entry }
  | { type: 'delete'; entry: Entry };

export function WriteLayer(props: { send?: Sender } = {}) {
  return (
    <Show when={currentInfo()?.writable && browserHandle()}>
      {(h) => <WriteMode handle={h()} send={props.send} />}
    </Show>
  );
}

/** True when a drag carries files from outside the page. */
const hasFiles = (e: DragEvent) => !!e.dataTransfer && [...(e.dataTransfer.types ?? [])].includes('Files');

function WriteMode(props: { handle: BrowserHandle; send?: Sender }) {
  // The handle is fixed for this mount; the parent Show remounts when it changes.
  const h = untrack(() => props.handle);
  const send = untrack(() => props.send);
  const [dialog, setDialog] = createSignal<Dialog | null>(null, { ownedWrite: true });
  const [renaming, setRenaming] = createSignal<string | null>(null, { ownedWrite: true });
  const [menu, setMenu] = createSignal<{ entry: Entry; x: number; y: number } | null>(null, { ownedWrite: true });
  const [drag, setDrag] = createSignal<{ count: number } | null>(null, { ownedWrite: true });
  const [showQueue, setShowQueue] = createSignal(false, { ownedWrite: true });
  let picker: HTMLInputElement | undefined;
  let camera: HTMLInputElement | undefined;
  const browsing = () => mode() === 'browse';
  // What the current folder allows. A hidden button is a courtesy: the server decides.
  const canUpload = () => h.can().includes('upload');
  const canMkdir = () => h.can().includes('mkdir');
  const canRename = () => h.can().includes('rename');
  const canDelete = () => h.can().includes('delete');
  const canMove = () => canRename() || (canDelete() && h.can().includes('read'));
  const canEdit = () => h.can().includes('edit');

  // ---- uploads ----
  let refreshing = false;
  let again = false;
  const refreshSoon = () => {
    if (refreshing) {
      again = true;
      return;
    }
    refreshing = true;
    h.refresh().finally(() => {
      refreshing = false;
      if (again) {
        again = false;
        refreshSoon();
      }
    });
  };
  const batchErrors = new Set<string>();
  const queue = new UploadQueue({
    send,
    maxUpload: () => currentInfo()?.maxUpload,
    user: () => currentInfo()?.user,
    uploadExpiry: () => currentInfo()?.uploadExpiry,
    onDone: (item: UploadItem) => {
      const dirs = touchedDirs(item.dir, item.name);
      dirs.forEach(invalidate);
      if (dirs.includes(h.dir())) refreshSoon();
    },
    onError: (item: UploadItem) => {
      // One toast per batch for an error that repeats, e.g. a dropped folder on a server without
      // mkdir fails every nested file the same way. The queue panel still lists each one.
      const msg = item.error ?? '';
      if (batchErrors.has(msg)) return;
      batchErrors.add(msg);
      toast(`Couldn't upload “${item.name}”: ${msg}`, { kind: 'error' });
    },
  });
  onCleanup(() => queue.cancelAll());
  // Callers check `canUpload` when the files are picked or dropped. The folder and whether it
  // allows overwriting are fixed then too, since a drop is read asynchronously and the user may
  // have navigated away by the time it finishes.
  const enqueue = (files: PickedFile[], dir = h.dir(), canOverwrite = canDelete(), onConflict: OnConflict = 'fail') => {
    if (!files.length) return;
    batchErrors.clear();
    queue.add(files, dir, canOverwrite, onConflict);
    setShowQueue(true);
  };
  const conflict = createMemo(() => (queue.version(), queue.conflict));
  const moreConflicts = () => (queue.version(), queue.items.filter((i) => i.status === 'conflict' || i.status === 'waiting').length > 1);

  // ---- actions ----
  const siblings = () => h.entries().map((e) => e.name);
  // One hidden input serves both capture entries: set what it accepts just before opening it.
  const takeCapture = (accept: string) => {
    if (!camera) return;
    camera.accept = accept;
    camera.click();
  };
  const openMkdir = () => browsing() && canMkdir() && setDialog({ type: 'mkdir' });
  // The folder is fixed when a dialog opens: the user may navigate while typing.
  const openNewFile = () => browsing() && canEdit() && !dialog() && setDialog({ type: 'newfile', dir: h.dir() });
  const openPaste = () => browsing() && canUpload() && !dialog() && setDialog({ type: 'paste', dir: h.dir() });
  const startRename = (e: Entry | undefined) => {
    if (!e || !browsing() || !canRename()) return;
    setMenu(null);
    if (h.view() === 'list') setRenaming(e.path);
    else setDialog({ type: 'rename', entry: e });
  };
  const askMove = (e: Entry | undefined) => {
    if (!e || !browsing() || !canMove()) return;
    setMenu(null);
    setDialog({ type: 'move', entry: e });
  };
  const askDelete = (e: Entry | undefined) => {
    if (!e || !browsing() || !canDelete()) return;
    setMenu(null);
    setDialog({ type: 'delete', entry: e });
  };
  // A refused trash delete may mean serv was restarted without --trash since the page loaded.
  // The dialog then closes, so deleting for good takes a new one that says so.
  const doDelete = async (e: Entry, trash: boolean, close: () => void) => {
    try {
      await deleteEntry(h, e, trash);
    } catch (x) {
      if (trash && isApiError(x) && x.status === 409) {
        const now = await refreshInfo().catch(() => undefined);
        if (now && now.trashExpiry === null) close();
      }
      throw x;
    }
  };
  const doRename = (e: Entry, name: string) =>
    name === e.name ? Promise.resolve(e) : renameEntry(h, e, name);

  const opts = { scope: 'browser' as const };
  useShortcut('shift+n', openMkdir, opts);
  useShortcut('shift+f', openNewFile, opts);
  useShortcut('shift+p', openPaste, opts);
  useShortcut('F2', () => startRename(h.selected()), opts);
  useShortcut('shift+m', () => askMove(h.selected()), opts);
  useShortcut('Delete', () => askDelete(h.selected()), opts);
  useShortcut('mod+Backspace', () => askDelete(h.selected()), opts);

  // ---- browser row additions ----
  // With neither rename nor delete there is nothing to put in the actions column or the menu, so no
  // slot is installed at all. The effect follows `can`: it is empty until the first listing loads.
  createEffect(
    () => canRename() || canDelete(),
    (any) => {
      if (!any) return;
      return setRowSlot({
        actions: (e) => (
          <>
            <Show when={canRename()}>
              <button class="ibtn" aria-label="Rename" title="Rename (F2)" onClick={() => startRename(e)}>
                <Icon name="rename" />
              </button>
            </Show>
            <Show when={canMove()}>
              <button class="ibtn" aria-label="Move" title="Move to… (Shift+M)" onClick={() => askMove(e)}>
                <Icon name="move" />
              </button>
            </Show>
            <Show when={canDelete()}>
              <button class="ibtn" aria-label="Delete" title="Delete" onClick={() => askDelete(e)}>
                <Icon name="trash" />
              </button>
            </Show>
          </>
        ),
        contextMenu: (entry, x, y) => setMenu({ entry, x, y }),
        // An inline rename field inside a draggable row can't select text in Firefox.
        draggable: (e) => canMove() && renaming() !== e.path,
        dropTarget: (p) => dragTarget() === p,
        editing: (p) => canRename() && renaming() === p,
        editor: (e) => (
          <InlineRename
            entry={e}
            siblings={siblings().filter((n) => n !== e.name)}
            onCommit={(name) => doRename(e, name)}
            onDone={() => setRenaming(null)}
          />
        ),
      });
    },
  );
  // Leaving the folder ends an inline rename.
  createEffect(h.dir, (d, prev) => {
    if (prev !== undefined && d !== prev) setRenaming(null);
  });

  // ---- drop target ----
  onSettled(() => {
    const root = h.root;
    let depth = 0;
    // Every file drag in browse mode is cancelled, so a miss never navigates the tab to the file
    // (and kills in-flight uploads). Only the overlay and the upload depend on `can`.
    const enter = (e: DragEvent) => {
      if (!hasFiles(e) || !browsing()) return;
      e.preventDefault();
      if (!canUpload()) return;
      depth++;
      setDrag({ count: e.dataTransfer?.items?.length ?? 0 });
    };
    const over = (e: DragEvent) => {
      if (!hasFiles(e) || !browsing()) return;
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = canUpload() ? 'copy' : 'none';
    };
    const leave = (e: DragEvent) => {
      if (!hasFiles(e)) return;
      depth = Math.max(0, depth - 1);
      if (!depth) setDrag(null);
    };
    const drop = (e: DragEvent) => {
      if (!hasFiles(e) || !browsing()) return;
      e.preventDefault();
      depth = 0;
      setDrag(null);
      if (!canUpload()) {
        toast('Uploads are not allowed in this folder.', { kind: 'error' });
        return;
      }
      if (!e.dataTransfer) return;
      const dir = h.dir();
      const overwrite = canDelete();
      filesFromDrop(e.dataTransfer).then(
        (files) => {
          if (files.length) enqueue(files, dir, overwrite);
          else toast('Nothing to upload in that drop.', { kind: 'error' });
        },
        (x) => toast(errorText(x), { kind: 'error' }),
      );
    };
    root.addEventListener('dragenter', enter);
    root.addEventListener('dragover', over);
    root.addEventListener('dragleave', leave);
    root.addEventListener('drop', drop);
    return () => {
      root.removeEventListener('dragenter', enter);
      root.removeEventListener('dragover', over);
      root.removeEventListener('dragleave', leave);
      root.removeEventListener('drop', drop);
    };
  });

  const actionsMount = () => h.root.closest('.app')?.querySelector<HTMLElement>('.hdr-top .actions') ?? null;
  const buttons = () => (
    <span class="wbtns" data-write>
      <Show when={canMkdir()}>
        <button class="btn hide-sm" onClick={openMkdir} title="New folder (Shift+N)">
          <Icon name="folderplus" />
          New folder
        </button>
      </Show>
      <Show when={canEdit()}>
        {/* Without upload there is no FAB to carry it on a phone, so it stays in the header. */}
        <button class={canUpload() ? 'btn hide-sm' : 'btn'} onClick={openNewFile} title="New file (Shift+F)">
          <Icon name="fileplus" />
          New file
        </button>
      </Show>
      <Show when={canUpload()}>
        <button class="btn hide-sm" onClick={openPaste} title="New paste (Shift+P)">
          <Icon name="paste" />
          New paste
        </button>
        <UploadButton variant="bar" dir={h.dir()} onFiles={() => picker?.click()} onCamera={takeCapture} onPaste={openPaste} onNewFile={canEdit() ? openNewFile : undefined} />
      </Show>
    </span>
  );

  return (
    <>
      <Show when={canUpload()}>
        <input
          type="file"
          multiple
          hidden
          data-upload-input
          ref={(el: HTMLInputElement) => (picker = el)}
          onChange={(e: Event) => {
            const el = e.currentTarget as HTMLInputElement;
            enqueue(filesFromInput(el.files));
            el.value = '';
          }}
        />
        <input
          type="file"
          accept="image/*"
          capture="environment"
          hidden
          data-camera-input
          ref={(el: HTMLInputElement) => (camera = el)}
          onChange={(e: Event) => {
            const el = e.currentTarget as HTMLInputElement;
            // A capture is always a new file, and iOS names every photo `image.jpg`: keep both.
            enqueue(filesFromInput(el.files), h.dir(), canDelete(), 'rename');
            el.value = '';
          }}
        />
      </Show>
      <Show when={browsing() && (canUpload() || canMkdir() || canEdit())}>
        <Show when={actionsMount()} fallback={buttons()}>
          {(m) => <Portal mount={m()}>{buttons()}</Portal>}
        </Show>
      </Show>
      <Show when={browsing() && canUpload()}>
        <Portal mount={h.root}>
          <UploadButton
            variant="fab"
            dir={h.dir()}
            onFiles={() => picker?.click()}
            onCamera={takeCapture}
            onPaste={openPaste}
            onNewFile={canEdit() ? openNewFile : undefined}
          />
        </Portal>
      </Show>
      <Show when={drag()}>
        {(d) => (
          <Portal mount={h.root}>
            <div class="drop" role="status" data-drop>
              <div class="bubble">
                <Icon name="upload" />
              </div>
              <h2>Drop to upload</h2>
              <p>
                Files go into <span class="path">{h.dir()}</span>
              </p>
              <Show when={d().count > 0}>
                <div class="chips-f">
                  <span class="chip">
                    {d().count} item{d().count === 1 ? '' : 's'}
                  </span>
                </div>
              </Show>
            </div>
          </Portal>
        )}
      </Show>
      <Show when={browsing()}>
        <MoveDrag handle={h} enabled={() => browsing() && canMove()} onMove={(e, d) => moveEntry(h, e, d)} />
      </Show>
      <Show when={showQueue() && queue.items.length > 0 && (queue.version(), true)}>
        <QueuePanel
          queue={queue}
          onClose={() => {
            queue.clear();
            setShowQueue(false);
          }}
        />
      </Show>
      <Show when={menu()}>{(m) => <RowMenu {...m()} canRename={canRename()} canMove={canMove()} canDelete={canDelete()} onClose={() => setMenu(null)} onRename={startRename} onMove={askMove} onDelete={askDelete} />}</Show>
      <Show when={dialog()}>
        {(d) => {
          const v = d();
          // Clears only this dialog, so a late close can't dismiss one opened since.
          const close = () => setDialog((cur) => (cur === v ? null : cur));
          if (v.type === 'mkdir')
            return <NewFolderDialog dir={h.dir()} siblings={siblings()} onCreate={(n) => createFolder(h, n)} onClose={close} />;
          if (v.type === 'newfile')
            return (
              <NewFileDialog
                dir={v.dir}
                siblings={h.dir() === v.dir ? siblings() : []}
                maxEdit={currentInfo()?.maxEdit}
                onSave={(n, t) => createFile(h, v.dir, n, t, () => dialog() === v)}
                onClose={close}
              />
            );
          if (v.type === 'paste')
            return (
              <NewPasteDialog
                dir={v.dir}
                siblings={h.dir() === v.dir ? siblings() : []}
                maxUpload={currentInfo()?.maxUpload}
                onSave={(n, t) => savePaste(h, v.dir, n, t, () => dialog() === v)}
                onClose={close}
              />
            );
          if (v.type === 'rename')
            return (
              <RenameDialog entry={v.entry} siblings={siblings()} onRename={(n) => doRename(v.entry, n)} onClose={close} />
            );
          if (v.type === 'move')
            return <MoveDialog entry={v.entry} onMove={(d) => moveEntry(h, v.entry, d)} onClose={close} />;
          return (
            <DeleteDialog
              entry={v.entry}
              trashExpiry={currentInfo()?.trashExpiry}
              onDelete={(trash) => doDelete(v.entry, trash, close)}
              onClose={close}
            />
          );
        }}
      </Show>
      <Show when={!dialog() && conflict()}>
        {(c) => (
          <ConflictDialog
            item={c()}
            more={moreConflicts()}
            canOverwrite={c().canOverwrite}
            onResolve={(r, all) => queue.resolve(c().id, r, all)}
          />
        )}
      </Show>
    </>
  );
}

/** The list view's inline name field. Enter commits, Esc cancels, and leaving the field commits. */
function InlineRename(props: {
  entry: Entry;
  siblings: readonly string[];
  onCommit: (name: string) => Promise<unknown>;
  onDone: () => void;
}) {
  let input: HTMLInputElement | undefined;
  let finished = false;
  const [err, setErr] = createSignal<string | null>(null, { ownedWrite: true });
  onSettled(() => {
    input?.focus();
    input?.setSelectionRange(0, stemLength(props.entry.name, props.entry.isDir));
  });
  const end = () => {
    if (finished) return;
    finished = true;
    props.onDone();
  };
  const commit = () => {
    if (finished || !input) return;
    const name = input.value;
    if (name === props.entry.name) return end();
    const bad = nameError(name, props.siblings);
    if (bad) {
      setErr(bad);
      toast(bad, { kind: 'error' });
      input.focus();
      return;
    }
    finished = true;
    props.onCommit(name).then(
      () => props.onDone(),
      (x) => {
        toast(errorText(x), { kind: 'error' });
        props.onDone();
      },
    );
  };
  const stop = (e: Event) => e.stopPropagation();
  return (
    <span class="ren" onClick={stop} onDblClick={stop} onPointerDown={stop}>
      <input
        ref={(el: HTMLInputElement) => (input = el)}
        class={'inp' + (err() ? ' err' : '')}
        value={props.entry.name}
        aria-label={`Rename ${props.entry.name}`}
        aria-invalid={err() ? 'true' : undefined}
        title={err() ?? undefined}
        autocomplete="off"
        spellcheck={false}
        onInput={() => setErr(null)}
        onKeyDown={(e: KeyboardEvent) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            e.stopPropagation();
            commit();
          } else if (e.key === 'Escape') {
            e.preventDefault();
            e.stopPropagation();
            end();
          }
        }}
        onBlur={() => {
          // A rejected name keeps focus; any other blur commits like Finder does.
          if (!err()) commit();
        }}
      />
    </span>
  );
}

/** Right-click menu on a row or tile. */
function RowMenu(props: {
  entry: Entry;
  x: number;
  y: number;
  canRename: boolean;
  canMove: boolean;
  canDelete: boolean;
  onClose: () => void;
  onRename: (e: Entry) => void;
  onMove: (e: Entry) => void;
  onDelete: (e: Entry) => void;
}) {
  let el: HTMLDivElement | undefined;
  const onDoc = (e: Event) => {
    if (el && !el.contains(e.target as Node)) props.onClose();
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.stopPropagation();
      props.onClose();
    }
  };
  document.addEventListener('pointerdown', onDoc, true);
  document.addEventListener('keydown', onKey, true);
  window.addEventListener('blur', props.onClose);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onDoc, true);
    document.removeEventListener('keydown', onKey, true);
    window.removeEventListener('blur', props.onClose);
  });
  onSettled(() => el?.querySelector<HTMLElement>('.mi')?.focus());
  const left = Math.max(8, Math.min(props.x, window.innerWidth - 228));
  const top = Math.max(8, Math.min(props.y, window.innerHeight - 176));
  const item = (label: string, kbd: string, icon: Parameters<typeof Icon>[0]['name'], run: () => void): JSX.Element => (
    <button
      class="mi"
      role="menuitem"
      onClick={() => {
        props.onClose();
        run();
      }}
    >
      <Icon name={icon} />
      {label}
      <small>{kbd}</small>
    </button>
  );
  return (
    <div
      class="menu wmenu"
      role="menu"
      aria-label={`Actions for ${props.entry.name}`}
      ref={(x: HTMLDivElement) => (el = x)}
      style={{ left: `${left}px`, top: `${top}px` }}
    >
      {item('Open', '↵', props.entry.isDir ? 'folder' : 'eye', () =>
        navigate(props.entry.isDir ? browseUrl(props.entry.path) : viewUrl(props.entry.path)),
      )}
      <Show when={props.canRename}>{item('Rename', 'F2', 'rename', () => props.onRename(props.entry))}</Show>
      <Show when={props.canMove}>{item('Move to…', 'Shift+M', 'move', () => props.onMove(props.entry))}</Show>
      <Show when={props.canMove && props.canDelete}>
        <div class="msep" />
      </Show>
      <Show when={props.canDelete}>{item('Delete', 'Del', 'trash', () => props.onDelete(props.entry))}</Show>
    </div>
  );
}
