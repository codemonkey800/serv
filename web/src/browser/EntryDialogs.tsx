// Details, Checksum and Share for one entry, as dialogs: a row has no lasting anchor for a popover,
// since rows are virtualized.
import { Portal, Show } from '@solidjs/web';
import type { JSX } from '@solidjs/web';
import { createEffect, createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { meta } from '../api/client';
import type { Entry, MetaResponse } from '../api/types';
import { browseUrl, dir, mode, viewUrl } from '../app/router';
import { Scrim } from '../lib/dialog';
import { formatRelativeTime, formatSize } from '../lib/format';
import { Icon } from '../lib/icons';
import { toast } from '../lib/toast';
import { copyText, ShareBody } from '../share';
import { ChecksumBody } from '../viewer/checksum';
import { kindLabel } from './order';
import { sizeText } from './shared';
import { sizes } from './sizes';

export interface EntryDialogRequest {
  type: 'details' | 'checksum' | 'share';
  entry: Entry;
}

const [request, setRequest] = createSignal<EntryDialogRequest | null>(null, { ownedWrite: true });

/** Opens a dialog for an entry, in place of any open one. */
export function openEntryDialog(r: EntryDialogRequest) {
  // A new object each time, so the host mounts a fresh dialog even for the same request.
  setRequest({ ...r });
}

export function closeEntryDialog() {
  setRequest(null);
}

const TITLE: Record<EntryDialogRequest['type'], string> = {
  details: 'Details of',
  checksum: 'Checksum of',
  share: 'Share',
};

async function copyPath(path: string) {
  if (await copyText(path)) toast('Path copied');
  else toast('Could not copy the path', { kind: 'error' });
}

/** `m:ss`, or `h:mm:ss` from an hour up. */
export function formatDuration(ms: number): string {
  const s = Math.round(ms / 1000);
  const two = (n: number) => String(n).padStart(2, '0');
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

function Row(props: { label: string; children: JSX.Element }) {
  return (
    <>
      <dt>{props.label}</dt>
      <dd>{props.children}</dd>
    </>
  );
}

/** A folder's size and file count, from the queue the list asks, so a size it has is reused. */
function FolderSize(props: { path: string }) {
  const path = untrack(() => props.path);
  onCleanup(sizes.want(path));
  const size = () => sizes.get(path);
  return (
    <>
      <Row label="Size">
        <Show when={size() !== undefined} fallback={<span class="spin" role="img" aria-label="Calculating size" />}>
          {sizeText(size() ?? null)}
        </Show>
      </Row>
      <Show when={size()}>
        {(s) => (
          <Row label="Contains">
            {(s().partial ? '≥ ' : '') + s().files.toLocaleString() + (s().files === 1 ? ' file' : ' files')}
          </Row>
        )}
      </Show>
    </>
  );
}

/** Dimensions and duration. A row is left out while unknown, and when the server can't tell. */
function MediaRows(props: { entry: Entry }) {
  const { path, kind } = untrack(() => props.entry);
  const [data, setData] = createSignal<MetaResponse | null>(null, { ownedWrite: true });
  const ctrl = new AbortController();
  onSettled(() => {
    meta(path, ctrl.signal).then(
      (m) => {
        if (!ctrl.signal.aborted) setData(m);
      },
      () => {},
    );
  });
  onCleanup(() => ctrl.abort());
  const dimensions = () => {
    const m = data();
    const width = m?.width ?? m?.video?.width;
    const height = m?.height ?? m?.video?.height;
    return width && height ? `${width} × ${height}` : null;
  };
  const duration = () => {
    const ms = kind === 'video' ? data()?.video?.durationMs : undefined;
    return ms ? formatDuration(ms) : null;
  };
  return (
    <>
      <Show when={dimensions()}>{(d) => <Row label="Dimensions">{d()}</Row>}</Show>
      <Show when={duration()}>{(d) => <Row label="Duration">{d()}</Row>}</Show>
    </>
  );
}

function Details(props: { entry: Entry }) {
  const e = untrack(() => props.entry);
  return (
    <dl class="edlg-dl">
      <Row label="Name">{e.name}</Row>
      <Row label="Path">
        <span class="path">{e.path}</span>
        <button
          type="button"
          class="ibtn"
          aria-label="Copy path"
          title="Copy path"
          onClick={() => void copyPath(e.path)}
        >
          <Icon name="copy" />
        </button>
      </Row>
      <Row label="Type">{kindLabel(e)}</Row>
      <Show when={e.isDir} fallback={<Row label="Size">{`${formatSize(e.size)} (${e.size.toLocaleString()} bytes)`}</Row>}>
        <FolderSize path={e.path} />
      </Show>
      <Show when={e.mtime > 0}>
        <Row label="Modified">{`${new Date(e.mtime).toLocaleString()} (${formatRelativeTime(e.mtime)})`}</Row>
      </Show>
      <Show when={e.isSymlink}>
        <Row label="Link to">{e.linkTarget ?? "a location serv doesn't show"}</Row>
      </Show>
      <Show when={e.kind === 'image' || e.kind === 'video'}>
        <MediaRows entry={e} />
      </Show>
    </dl>
  );
}

function EntryDialog(props: { request: EntryDialogRequest; onClose: () => void }) {
  const { type, entry } = untrack(() => props.request);
  const title = `${TITLE[type]} ${entry.name}`;
  let close: HTMLButtonElement | undefined;
  onSettled(() => close?.focus());
  return (
    <Scrim onClose={() => props.onClose()}>
      <div class="dlg edlg" role="dialog" aria-modal="true" aria-label={title}>
        <h2>{entry.name}</h2>
        {type === 'details' ? (
          <Details entry={entry} />
        ) : type === 'checksum' ? (
          <>
            <h3>SHA-256</h3>
            <ChecksumBody entry={entry} />
          </>
        ) : (
          <ShareBody href={location.origin + (entry.isDir ? browseUrl : viewUrl)(entry.path)} isFile={!entry.isDir} />
        )}
        <div class="acts">
          <button type="button" class="btn" ref={(el: HTMLButtonElement) => (close = el)} onClick={() => props.onClose()}>
            Close
          </button>
        </div>
      </div>
    </Scrim>
  );
}

function Opened(props: { request: EntryDialogRequest }) {
  const opener = document.activeElement as HTMLElement | null;
  const onClose = () => {
    closeEntryDialog();
    if (opener?.isConnected) opener.focus({ preventScroll: true });
  };
  return (
    <Portal mount={document.querySelector('.app') ?? document.body}>
      <EntryDialog request={untrack(() => props.request)} onClose={onClose} />
    </Portal>
  );
}

/** Rendered once, by the browser. Closed by a change of folder or mode. */
export function EntryDialogs() {
  createEffect(
    () => `${mode()}\n${dir()}`,
    (_, prev) => {
      if (prev !== undefined) closeEntryDialog();
    },
  );
  onCleanup(closeEntryDialog);
  return (
    <Show when={request()} keyed>
      {(r) => <Opened request={r} />}
    </Show>
  );
}
