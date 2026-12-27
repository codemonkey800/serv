// New folder, rename, delete and upload-conflict dialogs, from the approved browser.html mockup.
import { For, Show } from '@solidjs/web';
import type { JSX } from '@solidjs/web';
import { createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { folderSize } from '../api/client';
import { isApiError } from '../api/error';
import type { Entry, SizeResponse } from '../api/types';
import { sizeText } from '../browser/shared';
import { formatRetention, formatSize } from '../lib/format';
import { Icon, KindIcon } from '../lib/icons';
import { useShortcut } from '../lib/keys';
import { toast } from '../lib/toast';
import { runBatch } from './batch';
import { nameError, stemLength } from './names';
import type { UploadItem, Resolution } from './uploads';

/** The server's message for a failed write. */
export function errorText(e: unknown): string {
  if (isApiError(e)) return e.message;
  return e instanceof Error ? e.message : String(e);
}

/** `onClose` runs on Escape; a press outside the dialog runs `onOutside` when given, else `onClose`. */
export function Scrim(props: { onClose: () => void; onOutside?: () => void; children: JSX.Element }) {
  useShortcut('Escape', () => props.onClose(), { scope: 'dialog', inInput: true });
  return (
    <div
      class="scrim"
      role="presentation"
      onMouseDown={(e: MouseEvent) => {
        if (e.target === e.currentTarget) (props.onOutside ?? props.onClose)();
      }}
    >
      {props.children}
    </div>
  );
}

/** Shared by new folder and rename: one name field with live validation and a server error. */
function NameDialog(props: {
  title: string;
  intro?: JSX.Element;
  label: string;
  initial: string;
  /** How much of the initial value to select: the stem for files. */
  selectTo: number;
  submit: string;
  hint?: string;
  what: string;
  siblings: readonly string[];
  /** Return a promise; a rejection shows its message under the field and as a toast. */
  onSubmit: (name: string) => Promise<unknown>;
  onClose: () => void;
}) {
  const [value, setValue] = createSignal(props.initial, { ownedWrite: true });
  const [serverErr, setServerErr] = createSignal<string | null>(null, { ownedWrite: true });
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  let input: HTMLInputElement | undefined;
  const id = `wdlg-${Math.random().toString(36).slice(2, 8)}`;

  const err = () => serverErr() ?? nameError(value(), props.siblings, props.what);
  onSettled(() => {
    input?.focus();
    input?.setSelectionRange(0, props.selectTo);
  });

  const submit = (e: Event) => {
    e.preventDefault();
    if (busy() || nameError(value(), props.siblings, props.what)) return;
    setBusy(true);
    props.onSubmit(value()).then(
      () => props.onClose(),
      (x) => {
        const msg = errorText(x);
        setServerErr(msg);
        setBusy(false);
        toast(msg, { kind: 'error' });
      },
    );
  };

  return (
    <Scrim onClose={props.onClose}>
      <form class="dlg" role="dialog" aria-modal="true" aria-label={props.title} onSubmit={submit}>
        <h2>{props.title}</h2>
        <Show when={props.intro}>
          <p>{props.intro}</p>
        </Show>
        <div>
          <input
            ref={(el: HTMLInputElement) => (input = el)}
            class={'inp' + (err() ? ' err' : '')}
            value={value()}
            aria-label={props.label}
            aria-invalid={err() ? 'true' : undefined}
            aria-describedby={id}
            autocomplete="off"
            spellcheck={false}
            onInput={(e: InputEvent) => {
              setServerErr(null);
              setValue((e.currentTarget as HTMLInputElement).value);
            }}
          />
          <div class={'hint' + (err() ? ' err' : '')} id={id}>
            <Show when={err()} fallback={props.hint}>
              {(m) => (
                <>
                  <Icon name="alert" />
                  {m()}
                </>
              )}
            </Show>
          </div>
        </div>
        <div class="acts">
          <button class="btn" type="button" onClick={() => props.onClose()}>
            Cancel
          </button>
          <button class="btn pri" type="submit" disabled={busy() || !!err()}>
            {props.submit}
          </button>
        </div>
      </form>
    </Scrim>
  );
}

/** First free "New folder", "New folder 2", … among the siblings. */
export function freshFolderName(siblings: readonly string[]): string {
  if (!siblings.includes('New folder')) return 'New folder';
  for (let n = 2; ; n++) if (!siblings.includes(`New folder ${n}`)) return `New folder ${n}`;
}

export function NewFolderDialog(props: {
  dir: string;
  siblings: readonly string[];
  onCreate: (name: string) => Promise<unknown>;
  onClose: () => void;
}) {
  const initial = freshFolderName(props.siblings);
  return (
    <NameDialog
      title="New folder"
      intro={
        <>
          Create a folder inside <span class="path">{props.dir}</span>.
        </>
      }
      label="Folder name"
      initial={initial}
      selectTo={initial.length}
      submit="Create folder"
      what="item"
      siblings={props.siblings}
      onSubmit={props.onCreate}
      onClose={props.onClose}
    />
  );
}

export function RenameDialog(props: {
  entry: Entry;
  siblings: readonly string[];
  onRename: (name: string) => Promise<unknown>;
  onClose: () => void;
}) {
  return (
    <NameDialog
      title="Rename"
      label="New name"
      initial={props.entry.name}
      selectTo={stemLength(props.entry.name, props.entry.isDir)}
      submit="Rename"
      hint={props.entry.isDir ? "Slashes aren't allowed." : "The name is selected without its extension. Slashes aren't allowed."}
      what="item"
      siblings={props.siblings.filter((n) => n !== props.entry.name)}
      onSubmit={(name) => (name === props.entry.name ? Promise.resolve() : props.onRename(name))}
      onClose={props.onClose}
    />
  );
}

/** Folder size text for the delete dialog: `1.2 GB · 34 files`. */
function folderSummary(r: SizeResponse | null): string {
  if (!r) return 'Size unknown';
  return `${sizeText(r)} · ${r.files.toLocaleString()} file${r.files === 1 ? '' : 's'}`;
}

/** Each folder size walks a tree on the server, so past this many folders none is asked for (as the selection bar does). */
const MAX_SIZED_FOLDERS = 50;
/** How many of several entries the delete dialog names. */
const MAX_LISTED = 100;

interface DeleteProps {
  trashExpiry: number | null | undefined;
  /** `trash` is whether this dialog said the entry goes to the trash. */
  onDelete: (trash: boolean) => Promise<unknown>;
  onClose: () => void;
}

/**
 * Confirms a delete and names what goes. It says the delete is permanent, or, when `trashExpiry`
 * is a number (the server runs with `--trash`), that it goes to the trash for that many seconds.
 * Folder sizes are computed first, and the delete button waits for them, so the user sees what
 * goes before confirming.
 */
export function DeleteDialog(props: DeleteProps & { entries: Entry[] }) {
  // The entries are fixed for the life of the dialog.
  const entries = untrack(() => props.entries);
  return entries.length === 1 ? <DeleteOne {...props} entry={entries[0]} /> : <DeleteSeveral {...props} />;
}

/** The dialog's frame, warning slot and buttons, and the delete itself. */
function DeleteFrame(
  props: DeleteProps & {
    label: string;
    title: string;
    ready: boolean;
    warning: (trash: boolean) => JSX.Element;
    keep: string;
    children: JSX.Element;
  },
) {
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  let cancelBtn: HTMLButtonElement | undefined;
  const id = `wdel-${Math.random().toString(36).slice(2, 8)}`;
  onSettled(() => cancelBtn?.focus());

  const trash = () => typeof props.trashExpiry === 'number';
  const go = () => {
    if (busy() || !props.ready) return;
    setBusy(true);
    props.onDelete(trash()).then(
      () => props.onClose(),
      (x) => {
        setBusy(false);
        toast(errorText(x), { kind: 'error' });
      },
    );
  };

  return (
    <Scrim onClose={props.onClose}>
      <div class="dlg" role="alertdialog" aria-modal="true" aria-label={props.label} aria-describedby={id}>
        <h2>
          {props.title}
          {trash() ? '?' : ' permanently?'}
        </h2>
        {props.children}
        <div class="warn" id={id}>
          <Icon name="alert" />
          {props.warning(trash())}
        </div>
        <div class="acts">
          <button class="btn" type="button" ref={(el: HTMLButtonElement) => (cancelBtn = el)} onClick={() => props.onClose()}>
            {props.keep}
          </button>
          <button class="btn dng" type="button" disabled={busy() || !props.ready} onClick={go}>
            <Icon name="trash" />
            {trash() ? 'Move to trash' : 'Delete permanently'}
          </button>
        </div>
      </div>
    </Scrim>
  );
}

function DeleteOne(props: DeleteProps & { entry: Entry }) {
  const [size, setSize] = createSignal<SizeResponse | null | undefined>(props.entry.isDir ? undefined : null, {
    ownedWrite: true,
  });

  if (props.entry.isDir) {
    const ctrl = new AbortController();
    folderSize(props.entry.path, ctrl.signal).then(
      (r) => setSize(r),
      () => !ctrl.signal.aborted && setSize(null),
    );
    onCleanup(() => ctrl.abort());
  }

  const noun = () => (props.entry.isDir ? 'folder' : 'file');

  return (
    <DeleteFrame
      trashExpiry={props.trashExpiry}
      onDelete={props.onDelete}
      onClose={props.onClose}
      label={`Delete ${props.entry.name}`}
      title={`Delete “${props.entry.name}”`}
      keep={`Keep ${noun()}`}
      ready={!props.entry.isDir || size() !== undefined}
      warning={(trash) =>
        trash ? (
          <span>
            <b>It goes to the trash.</b>{' '}
            {props.entry.isDir ? 'The folder and everything in it are' : 'The file is'} moved to serv's trash and removed for
            good after {formatRetention(props.trashExpiry ?? 0)}. Until then, whoever runs this server can restore it from
            disk.
          </span>
        ) : (
          <span>
            <b>This can't be undone.</b>{' '}
            {props.entry.isDir
              ? 'The folder and everything in it are deleted from disk right away. serv has no trash to restore them from.'
              : 'The file is deleted from disk right away. serv has no trash to restore it from.'}
          </span>
        )
      }
    >
      <div class="dl-list">
        <div>
          <KindIcon kind={props.entry.isDir ? 'directory' : props.entry.kind} />
          <span class="dl-nm">{props.entry.name}</span>
          <small>
            <Show when={props.entry.isDir} fallback={formatSize(props.entry.size)}>
              <Show when={size() !== undefined} fallback={<i class="spin" role="status" aria-label="Calculating size" />}>
                {folderSummary(size() ?? null)}
              </Show>
            </Show>
          </small>
        </div>
      </div>
    </DeleteFrame>
  );
}

function DeleteSeveral(props: DeleteProps & { entries: Entry[] }) {
  const entries = untrack(() => props.entries);
  const count = entries.length.toLocaleString();
  const folders = entries.filter((e) => e.isDir);
  const sized = folders.length > MAX_SIZED_FOLDERS ? [] : folders;
  // A folder's size by path: null when the request failed, missing until it arrives.
  const [got, setGot] = createSignal<ReadonlyMap<string, SizeResponse | null>>(new Map(), { ownedWrite: true });
  const [asking, setAsking] = createSignal(sized.length, { ownedWrite: true });

  const ctrl = new AbortController();
  onCleanup(() => ctrl.abort());
  // Fresh sizes, so the total is what goes now, a few at a time.
  void runBatch(
    sized,
    async (f) => {
      const r = await folderSize(f.path, ctrl.signal).catch(() => null);
      if (ctrl.signal.aborted) return;
      setGot((m) => new Map(m).set(f.path, r));
      setAsking((n) => n - 1);
    },
    { signal: ctrl.signal },
  );

  const total = () => {
    let bytes = 0;
    let files = 0;
    // A folder that wasn't asked for, failed or was cut short makes the sum a lower bound.
    let atLeast = folders.length > sized.length;
    for (const e of entries) {
      if (!e.isDir) {
        bytes += e.size;
        files++;
        continue;
      }
      const r = got().get(e.path);
      bytes += r?.bytes ?? 0;
      files += r?.files ?? 0;
      if (sized.length && (!r || r.partial)) atLeast = true;
    }
    const n = `${files.toLocaleString()} file${files === 1 ? '' : 's'}`;
    return `${atLeast ? '≥ ' : ''}${formatSize(bytes)} · ${n}`;
  };
  const rowSize = (e: Entry) => {
    if (!e.isDir) return formatSize(e.size);
    const r = got().get(e.path);
    if (r !== undefined) return folderSummary(r);
    return sized.length ? <i class="spin" aria-hidden="true" /> : 'folder';
  };
  const what = folders.length ? ', and everything in any folders among them,' : '';

  return (
    <DeleteFrame
      trashExpiry={props.trashExpiry}
      onDelete={props.onDelete}
      onClose={props.onClose}
      label={`Delete ${count} items`}
      title={`Delete ${count} items`}
      keep="Keep items"
      ready={asking() === 0}
      warning={(trash) =>
        trash ? (
          <span>
            <b>They go to the trash.</b> These items{what} are moved to serv's trash and removed for good after{' '}
            {formatRetention(props.trashExpiry ?? 0)}. Until then, whoever runs this server can restore them from disk.
          </span>
        ) : (
          <span>
            <b>This can't be undone.</b> These items{what} are deleted from disk right away. serv has no trash to restore
            them from.
          </span>
        )
      }
    >
      <div class="dl-list">
        <For each={entries.slice(0, MAX_LISTED)}>
          {(e) => (
            <div>
              <KindIcon kind={e.isDir ? 'directory' : e.kind} />
              <span class="dl-nm">{e.name}</span>
              <small>{rowSize(e)}</small>
            </div>
          )}
        </For>
        <Show when={entries.length > MAX_LISTED}>
          <div class="dl-more">and {(entries.length - MAX_LISTED).toLocaleString()} more</div>
        </Show>
      </div>
      <div class="dl-total">
        <span>Total</span>
        <Show when={asking() === 0} fallback={<i class="spin" role="status" aria-label="Calculating size" />}>
          <span class="num">{total()}</span>
        </Show>
      </div>
    </DeleteFrame>
  );
}

/** The 409 prompt for an upload whose name is taken. */
export function ConflictDialog(props: {
  item: UploadItem;
  more: boolean;
  /** False when the caller lacks `delete`: replacing a file is not offered. */
  canOverwrite: boolean;
  onResolve: (r: Resolution, all: boolean) => void;
}) {
  const [all, setAll] = createSignal(false, { ownedWrite: true });
  let keepBtn: HTMLButtonElement | undefined;
  onSettled(() => keepBtn?.focus());
  const pick = (r: Resolution) => props.onResolve(r, all());
  return (
    <Scrim onClose={() => pick('skip')}>
      <div class="dlg" role="alertdialog" aria-modal="true" aria-label="File already exists">
        <h2>“{props.item.original.split('/').pop()}” already exists</h2>
        <p>
          <span class="path">{props.item.dir + props.item.original}</span> is already there.{' '}
          {props.canOverwrite
            ? 'Replace it, skip this file, or keep both with a numbered copy.'
            : 'Skip this file, or keep both with a numbered copy.'}
        </p>
        <Show when={props.more}>
          <label class="ck">
            <input type="checkbox" checked={all()} onChange={(e: Event) => setAll((e.currentTarget as HTMLInputElement).checked)} />
            Do the same for every conflict in this upload
          </label>
        </Show>
        <div class="acts">
          <button class="btn" type="button" onClick={() => pick('skip')}>
            Skip
          </button>
          <button class="btn" type="button" ref={(el: HTMLButtonElement) => (keepBtn = el)} onClick={() => pick('keep')}>
            Keep both
          </button>
          <Show when={props.canOverwrite}>
            <button class="btn pri" type="button" onClick={() => pick('overwrite')}>
              Overwrite
            </button>
          </Show>
        </div>
      </div>
    </Scrim>
  );
}
