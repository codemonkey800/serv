import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal } from 'solid-js';
import { zipEntryUrl, zipList } from '../../api/client';
import { isAbort, isApiError } from '../../api/error';
import type { ZipEntry } from '../../api/types';
import { entry as entryParam, navigate, path, viewUrl } from '../../app/router';
import { formatRelativeTime, formatSize } from '../../lib/format';
import { Icon, KindIcon } from '../../lib/icons';
import { toast } from '../../lib/toast';
import { createVirtualizer } from '../../lib/virtual';
import Fallback from '../fallback';
import type { ViewerProps } from '../types';
import {
  archiveCrumbs,
  archiveDownloadUrl,
  archiveType,
  entryHref,
  firstImage,
  isComic,
  prefixOf,
  totals,
} from './archive';
import './archive.css';

/** Row and header heights, in px. They match archive.css. */
export const ROW_H = 40;
export const HEAD_H = 36;

type State =
  | { key: string; status: 'ok'; entries: ZipEntry[] }
  | { key: string; status: 'missing' }
  | { key: string; status: 'error'; message: string; unsupported: boolean };

function IconInfo() {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2">
        <circle cx="12" cy="12" r="10" />
        <path d="M12 16v-4m0-4h.01" />
      </g>
    </svg>
  );
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/**
 * Read-only listing of a zip, cbz or jar, one level at a time. The level comes from the router's
 * `entry` param when it ends in `/`. Files open in the frame with `?view&entry=<name>`.
 */
export default function ArchiveViewer(props: ViewerProps) {
  // An archive opened as an entry of another archive: zip/list can only read files on disk.
  const nested = () => {
    const e = entryParam();
    return e != null && e !== '' && !e.endsWith('/');
  };
  return (
    <Show
      when={!nested()}
      fallback={
        <Fallback
          {...props}
          reason="Archives inside archives can't be listed"
          detail="Download it to open it on your device."
        />
      }
    >
      <Listing {...props} />
    </Show>
  );
}

function Listing(props: ViewerProps) {
  let scrollEl: HTMLDivElement | undefined;

  const archive = () => path();
  const prefix = () => prefixOf(entryParam());
  const key = createMemo(() => `${archive()}\n${prefix()}`);
  const archiveName = () => archive().slice(archive().lastIndexOf('/') + 1);

  // ---- one level of the archive ----
  const [state, setState] = createSignal<State | null>(null, { ownedWrite: true });
  createEffect(
    () => ({ k: key(), a: archive(), p: prefix() }),
    ({ k, a, p }) => {
      const ctrl = new AbortController();
      zipList(a, p || undefined, ctrl.signal).then(
        (l) => {
          if (!ctrl.signal.aborted) setState({ key: k, status: 'ok', entries: l.entries });
        },
        (e: unknown) => {
          if (isAbort(e) || ctrl.signal.aborted) return;
          if (isApiError(e) && e.code === 'not_found') setState({ key: k, status: 'missing' });
          else
            setState({
              key: k,
              status: 'error',
              message: e instanceof Error ? e.message : String(e),
              unsupported: isApiError(e) && e.code === 'unsupported',
            });
        },
      );
      return () => ctrl.abort();
    },
  );
  const current = createMemo(() => {
    const s = state();
    return s && s.key === key() ? s : null;
  });
  const rows = createMemo<ZipEntry[]>(() => {
    const s = current();
    return s?.status === 'ok' ? s.entries : [];
  });
  const sum = createMemo(() => totals(rows()));

  // ---- virtual rows ----
  const v = createVirtualizer(() => {
    const list = rows();
    return {
      count: list.length,
      getScrollElement: () => scrollEl ?? null,
      estimateSize: () => ROW_H,
      getItemKey: (i: number) => list[i]?.entry ?? i,
      overscan: 10,
      // The sticky header sits above the rows inside the scroll element.
      scrollMargin: HEAD_H,
      initialRect: { width: 800, height: 640 },
    };
  });
  // A new level starts at the top.
  createEffect(key, () => {
    if (scrollEl) scrollEl.scrollTop = 0;
  });

  // ---- actions ----
  const readComic = async () => {
    const a = archive();
    try {
      const img = await firstImage(a);
      if (img) navigate(viewUrl(a, img.entry));
      else toast('No images in this archive');
    } catch (e) {
      if (!isAbort(e)) toast(e instanceof Error ? e.message : "Couldn't read the archive", { kind: 'error' });
    }
  };
  createEffect(
    () => isComic(archiveName()),
    (comic) => {
      props.setActions(comic ? [{ id: 'read-comic', label: 'Read as comic', run: () => void readComic() }] : []);
    },
  );

  const meta = () => {
    const t = sum();
    const parts: string[] = [];
    if (t.folders) parts.push(plural(t.folders, 'folder', 'folders'));
    parts.push(plural(t.files, 'file', 'files'));
    if (t.files) parts.push(`${formatSize(t.size)} unpacked`, `${formatSize(t.packed)} packed`);
    return parts.join(' · ');
  };

  return (
    <div class="archv" data-viewer="archive">
      <div class="dtool">
        <span class="chip">{archiveType(archiveName())}</span>
        <nav class="acrumbs" aria-label="Archive folders">
          <For each={archiveCrumbs(archive(), prefix())}>
            {(c, i) => (
              <>
                <Show when={i() > 0}>
                  <Icon name="chr" />
                </Show>
                <a href={c.href} aria-current={c.current ? 'page' : undefined} data-crumb>
                  {c.name}
                </a>
              </>
            )}
          </For>
        </nav>
        <Show when={current()?.status === 'ok'}>
          <span class="meta" data-meta>
            {meta()}
          </span>
        </Show>
        <span class="sp" />
        <a class="btn pri" href={archiveDownloadUrl(archive())} download={archiveName()} data-action="download-archive">
          <Icon name="download" />
          Download .{archiveType(archiveName()).toLowerCase()}
        </a>
      </div>
      <Show
        when={current()}
        fallback={<div class="vload" aria-busy="true" />}
      >
        {(s) => (
          <Show when={s().status === 'ok'} fallback={<Problem state={s()} archive={archive()} prefix={prefix()} />}>
            <div class="arch" ref={(el) => (scrollEl = el)}>
              <div class="ar h" aria-hidden="true">
                <span>Name</span>
                <span class="r">Size</span>
                <span class="r hide-sm">Packed</span>
                <span class="r hide-sm">Modified</span>
                <span />
              </div>
              <Show when={rows().length > 0} fallback={<p class="aempty">This folder is empty.</p>}>
                <div class="arows" role="list" style={{ height: `${v.totalSize() - HEAD_H}px` }}>
                  <For each={v.items()} keyed={(it) => it.key}>
                    {(item) => {
                      const z = () => rows()[item().index] as ZipEntry | undefined;
                      return (
                        <Show when={z()}>
                          {(e) => (
                            <Row z={e()} archive={archive()} top={item().start - HEAD_H} />
                          )}
                        </Show>
                      );
                    }}
                  </For>
                </div>
              </Show>
            </div>
          </Show>
        )}
      </Show>
      <div class="note">
        <IconInfo />
        This is a read-only listing. serv doesn't unpack archives on the host.
      </div>
    </div>
  );
}

function Row(props: { z: ZipEntry; archive: string; top: number }) {
  const label = () => (props.z.isDir && !props.z.name.endsWith('/') ? props.z.name + '/' : props.z.name);
  return (
    <div
      class="ar"
      role="listitem"
      style={{ top: `${props.top}px` }}
      data-entry={props.z.entry}
      data-dir={props.z.isDir ? '' : undefined}
    >
      <a class="nm" href={entryHref(props.archive, props.z)} title={props.z.entry}>
        <KindIcon kind={props.z.isDir ? 'directory' : props.z.kind} />
        <span>{label()}</span>
      </a>
      <span class="r">{props.z.isDir ? '—' : formatSize(props.z.size)}</span>
      <span class="r hide-sm">{props.z.isDir ? '—' : formatSize(props.z.compressedSize)}</span>
      <span class="r hide-sm">{props.z.mtime ? formatRelativeTime(props.z.mtime) : '—'}</span>
      <span class="dl">
        <Show when={!props.z.isDir}>
          <a
            class="ibtn"
            href={zipEntryUrl(props.archive, props.z.entry)}
            download={props.z.name}
            aria-label={`Download ${props.z.name}`}
            title="Download entry"
            data-action="download-entry"
          >
            <Icon name="download" />
          </a>
        </Show>
      </span>
    </div>
  );
}

function Problem(props: { state: State; archive: string; prefix: string }) {
  const s = () => props.state;
  const head = () => {
    const st = s();
    if (st.status === 'missing') return props.prefix ? 'No such entry' : 'Archive not found';
    if (st.status === 'error' && st.unsupported) return "This archive can't be opened";
    return "Couldn't list this archive";
  };
  const detail = () => {
    const st = s();
    if (st.status === 'missing')
      return props.prefix ? `“${props.prefix}” isn't in this archive.` : 'The file may have been moved or deleted.';
    return st.status === 'error' ? st.message : '';
  };
  return (
    <div class="unsup" data-state={s().status}>
      <div class="ucard">
        <KindIcon kind="archive" class="xl big" />
        <h2>{head()}</h2>
        <Show when={detail()}>
          <p>{detail()}</p>
        </Show>
        <Show when={s().status === 'missing' && props.prefix}>
          <div class="btns">
            <a class="btn" href={viewUrl(props.archive)}>
              Back to the archive
            </a>
          </div>
        </Show>
      </div>
    </div>
  );
}
