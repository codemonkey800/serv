// Write mode: drag-and-drop, picker and camera uploads, pastes, new folder, rename, move, copy and delete. Mounted only when
// the server has a write operation on; each action also needs its operation in the folder's `can`. It plugs into the browser through its hooks.
import { Portal, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, flush, onCleanup, onSettled, untrack } from 'solid-js';
import { invalidate } from '../api/cache';
import { isApiError } from '../api/error';
import { currentInfo, refreshInfo } from '../api/info';
import type { Entry, Op, OnConflict } from '../api/types';
import { folderHeader } from '../app/chrome';
import { browseUrl, mode, navigate, viewUrl } from '../app/router';
import { registerBatchActions, type BatchAction, type BatchContext } from '../browser/batch';
import {
  registerEntryActions,
  registerFolderActions,
  type EntryAction,
  type EntryContext,
  type FolderAction,
  type FolderContext,
} from '../browser/entry';
import { browserHandle, setRowSlot, type BrowserHandle } from '../browser/hooks';
import { Icon } from '../lib/icons';
import { sizes } from '../browser/sizes';
import { toast } from '../lib/toast';
import { BatchProgress, type Batch } from './BatchProgress';
import { CopyProgress, type CopyJob } from './CopyProgress';
import { ConflictDialog, DeleteDialog, errorText, NewFolderDialog, RenameDialog } from './Dialogs';
import { MoveDialog } from './MoveDialog';
import { dragTarget, MoveDrag } from './MoveDrag';
import { filesFromDrop, filesFromInput, type PickedFile } from './drop';
import { nameError, parentDir, stemLength, touchedDirs } from './names';
import { NewFileDialog } from './NewFileDialog';
import { createFile } from './newfile';
import { NewPasteDialog } from './PasteDialog';
import { savePaste } from './paste';
import {
  copyEntry,
  createFolder,
  deleteEntries,
  deleteEntry,
  moveEntries,
  moveEntry,
  renameEntry,
  withAncestors,
} from './ops';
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
  | { type: 'move'; entries: Entry[] }
  | { type: 'copy'; entry: Entry }
  | { type: 'delete'; entries: Entry[] };

/** Moving takes `rename`, or `read` and `delete` to take the entry out. The server decides. */
const movable = (can: readonly Op[]) => can.includes('rename') || (can.includes('delete') && can.includes('read'));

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
  const [drag, setDrag] = createSignal<{ count: number } | null>(null, { ownedWrite: true });
  const [showQueue, setShowQueue] = createSignal(false, { ownedWrite: true });
  // The batch delete or move that is running or being reported, one at a time.
  const [batch, setBatch] = createSignal<Batch | null>(null, { ownedWrite: true });
  // The Duplicate that is running, or the copy being reported.
  const [copying, setCopying] = createSignal<CopyJob | null>(null, { ownedWrite: true });
  // The folder "Upload here…" picks for. Null sends the picked files to the browsed folder.
  let pickTarget: string | null = null;
  let picker: HTMLInputElement | undefined;
  let camera: HTMLInputElement | undefined;
  const browsing = () => mode() === 'browse';
  // What the current folder allows. A hidden button is a courtesy: the server decides.
  const canUpload = () => h.can().includes('upload');
  const canMkdir = () => h.can().includes('mkdir');
  const canRename = () => h.can().includes('rename');
  const canDelete = () => h.can().includes('delete');
  const canMove = () => movable(h.can());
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
      // "Upload here…" fills a folder that isn't the browsed one: its row asks for its size again.
      if (item.dir !== h.dir()) sizes.forget(withAncestors(item.dir));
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
  // Nothing new starts over a running batch, copy or dialog: the scrim stops the pointer, not Tab and Enter.
  const idle = () => browsing() && !batch() && !copying() && !dialog();
  const openMkdir = () => idle() && canMkdir() && setDialog({ type: 'mkdir' });
  // The folder is fixed when a dialog opens: the user may navigate while typing.
  const openNewFile = () => idle() && canEdit() && setDialog({ type: 'newfile', dir: h.dir() });
  const openPaste = () => idle() && canUpload() && setDialog({ type: 'paste', dir: h.dir() });
  // Every way to the file picker comes through here, so a target left over from a cancelled
  // "Upload here…" can't catch a later upload. The click must stay in the user's gesture.
  const openPicker = (target: string | null = null) => {
    pickTarget = target;
    picker?.click();
  };
  const startRename = (e: Entry | undefined) => {
    if (!e || !idle() || !canRename()) return;
    if (h.view() === 'list') setRenaming(e.path);
    else setDialog({ type: 'rename', entry: e });
  };
  const askMove = (entries: Entry[]) => {
    if (!entries.length || !idle() || !canMove()) return;
    setDialog({ type: 'move', entries });
  };
  const askDelete = (entries: Entry[]) => {
    if (!entries.length || !idle() || !canDelete()) return;
    setDialog({ type: 'delete', entries });
  };
  const askCopy = (entry: Entry) => idle() && setDialog({ type: 'copy', entry });
  const duplicate = (entry: Entry) => {
    if (!idle()) return;
    const dest = parentDir(entry.path);
    setCopying({
      verb: 'duplicate',
      name: entry.name,
      isDir: entry.isDir,
      dest,
      run: (signal) => copyEntry(h, entry, dest, { numbered: true, signal }),
    });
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

  // ---- batches ----
  const startBatch = (verb: Batch['verb'], entries: Entry[], success: string, run: Batch['run']) => {
    const dir = h.dir();
    const kept = (paths: ReadonlySet<string>) => {
      // Writes are batched; flush so the selection the batch left is readable.
      flush();
      return h.dir() === dir && h.selection().some((e) => paths.has(e.path));
    };
    setBatch({ verb, total: entries.length, success, run, kept });
  };
  const deleteMany = (entries: Entry[], trash: boolean) =>
    startBatch('delete', entries, `Deleted ${entries.length.toLocaleString()} items`, async (opts) => {
      const results = await deleteEntries(h, entries, trash, opts);
      // A refused trash delete may mean serv was restarted without --trash since the page loaded.
      if (trash && results.some((r) => isApiError(r.error) && r.error.status === 409))
        await refreshInfo().catch(() => {});
      return results;
    });
  const moveMany = (entries: Entry[], dest: string) =>
    startBatch('move', entries, `Moved ${entries.length.toLocaleString()} items to ${dest}`, (opts) =>
      moveEntries(h, entries, dest, opts),
    );
  const MOVE_KEYS = ['shift+m'];
  const DELETE_KEYS = ['Delete', 'mod+Backspace'];
  // What move and delete are called and bound to, on one entry and on a selection alike.
  const MOVE = { id: 'move', label: 'Move to…', icon: 'move', kbd: 'Shift+M', keys: MOVE_KEYS } as const;
  const DELETE = { id: 'delete', label: 'Delete', icon: 'trash', kbd: 'Del', keys: DELETE_KEYS, danger: true } as const;
  const writeActions = (ctx: BatchContext): BatchAction[] => {
    const out: BatchAction[] = [];
    if (movable(ctx.can)) out.push({ ...MOVE, run: (c) => askMove(c.entries) });
    if (ctx.can.includes('delete')) out.push({ ...DELETE, run: (c) => askDelete(c.entries) });
    return out;
  };
  const writeEntryActions = (ctx: EntryContext): EntryAction[] => {
    const out: EntryAction[] = [];
    const { entry, can } = ctx;
    // A search result's menu has no row to upload from.
    if (entry.isDir && can.includes('upload') && ctx.where === 'browser')
      out.push({
        id: 'upload-here',
        label: 'Upload here…',
        icon: 'upload',
        group: 'change',
        run: (c) => idle() && openPicker(c.entry.path),
      });
    if (ctx.can.includes('rename'))
      out.push({
        id: 'rename',
        label: 'Rename',
        icon: 'rename',
        group: 'change',
        kbd: 'F2',
        keys: ['F2'],
        run: (c) => startRename(c.entry),
      });
    if (movable(ctx.can)) out.push({ ...MOVE, group: 'change', run: (c) => askMove([c.entry]) });
    // The server never copies a link. Past the browsed folder nothing is known to offer a copy by.
    if (!entry.isSymlink && can.includes('read') && ctx.dir === h.dir()) {
      if (currentInfo()?.writable)
        out.push({ id: 'copy-to', label: 'Copy to…', icon: 'copyto', group: 'change', run: (c) => askCopy(c.entry) });
      if (can.includes(entry.isDir ? 'mkdir' : 'upload'))
        out.push({ id: 'duplicate', label: 'Duplicate', icon: 'files', group: 'change', run: (c) => duplicate(c.entry) });
    }
    if (ctx.can.includes('delete')) out.push({ ...DELETE, group: 'delete', run: (c) => askDelete([c.entry]) });
    return out;
  };
  const writeFolderActions = (ctx: FolderContext): FolderAction[] => {
    const out: FolderAction[] = [];
    const add = (op: Op, action: Omit<FolderAction, 'group'>) => {
      if (ctx.can.includes(op)) out.push({ ...action, group: 'new' });
    };
    add('mkdir', { id: 'new-folder', label: 'New folder', icon: 'folderplus', kbd: 'Shift+N', keys: ['shift+n'], run: openMkdir });
    add('edit', { id: 'new-file', label: 'New file', icon: 'fileplus', kbd: 'Shift+F', keys: ['shift+f'], run: openNewFile });
    add('upload', { id: 'new-paste', label: 'New paste', icon: 'paste', kbd: 'Shift+P', keys: ['shift+p'], run: openPaste });
    add('upload', { id: 'upload', label: 'Upload', icon: 'upload', run: () => idle() && openPicker() });
    return out;
  };
  // After the browser's own actions, which register at 0.
  onSettled(() => registerBatchActions(writeActions, 1, [...MOVE_KEYS, ...DELETE_KEYS]));
  onSettled(() => registerEntryActions(writeEntryActions, 1, ['F2', ...MOVE_KEYS, ...DELETE_KEYS]));
  onSettled(() => registerFolderActions(writeFolderActions, 1, ['shift+n', 'shift+f', 'shift+p']));

  // ---- browser row additions ----
  // Dragging and the inline rename field. With neither rename nor move there is nothing to add, so no
  // slot is installed at all. The effect follows `can`: it is empty until the first listing loads.
  createEffect(
    () => canRename() || canMove(),
    (any) => {
      if (!any) return;
      return setRowSlot({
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
  // Leaving the folder ends an inline rename and forgets where "Upload here…" was picking for.
  createEffect(h.dir, (d, prev) => {
    if (prev === undefined || d === prev) return;
    setRenaming(null);
    pickTarget = null;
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

  const actionsMount = () =>
    (folderHeader() ?? h.root.closest('.app'))?.querySelector<HTMLElement>('.hdr-top .actions') ?? null;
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
        <UploadButton variant="bar" dir={h.dir()} onFiles={() => openPicker()} onCamera={takeCapture} onPaste={openPaste} onNewFile={canEdit() ? openNewFile : undefined} />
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
            const target = pickTarget ?? h.dir();
            pickTarget = null;
            enqueue(filesFromInput(el.files), target);
            el.value = '';
          }}
          onCancel={() => (pickTarget = null)}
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
        <Show keyed when={actionsMount()} fallback={buttons()}>
          {(m) => <Portal mount={m}>{buttons()}</Portal>}
        </Show>
      </Show>
      <Show when={browsing() && canUpload()}>
        <Portal mount={h.root}>
          <UploadButton
            variant="fab"
            dir={h.dir()}
            onFiles={() => openPicker()}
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
        <MoveDrag
          handle={h}
          enabled={() => browsing() && canMove()}
          onMove={(e, d) => moveEntry(h, e, d)}
          onMoveMany={(entries, d) => !batch() && !copying() && moveMany(entries, d)}
        />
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
            return (
              <MoveDialog
                entries={v.entries}
                onMove={async (d) => {
                  if (v.entries.length === 1) return moveEntry(h, v.entries[0], d);
                  close();
                  moveMany(v.entries, d);
                }}
                onClose={close}
              />
            );
          if (v.type === 'copy')
            return (
              <MoveDialog
                verb="copy"
                entries={[v.entry]}
                onMove={async (dest, signal) => {
                  const result = await copyEntry(h, v.entry, dest, { signal });
                  // The toast, or the report of what wasn't copied, once this dialog has closed.
                  setCopying({ verb: 'copy', name: v.entry.name, isDir: v.entry.isDir, dest, run: () => Promise.resolve(result) });
                }}
                onClose={close}
              />
            );
          return (
            <DeleteDialog
              entries={v.entries}
              trashExpiry={currentInfo()?.trashExpiry}
              onDelete={async (trash) => {
                if (v.entries.length === 1) return doDelete(v.entries[0], trash, close);
                close();
                deleteMany(v.entries, trash);
              }}
              onClose={close}
            />
          );
        }}
      </Show>
      <Show when={batch()}>{(b) => <BatchProgress batch={b()} onClose={() => setBatch(null)} />}</Show>
      <Show when={copying()}>{(j) => <CopyProgress job={j()} onClose={() => setCopying(null)} />}</Show>
      <Show when={!dialog() && !batch() && !copying() && conflict()}>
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
