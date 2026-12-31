import { dynamic, For, Loading, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, runWithOwner, untrack, type Component } from 'solid-js';
import { invalidate, list, listings } from '../api/cache';
import { zipEntryUrl, zipList } from '../api/client';
import { isAbort } from '../api/error';
import { currentInfo, info } from '../api/info';
import type { Entry, Listing, Op, ZipEntry } from '../api/types';
import { BrandMark } from '../app/chrome';
import { Breadcrumbs, crumbs, type Crumb } from '../app/crumbs';
import { browseUrl, dir, entry as zipEntryParam, navigate, path, rawUrl, setNavGuard, viewUrl } from '../app/router';
import { single } from '../app/single';
import { startDownload } from '../browser/download';
import { browserHandle } from '../browser/hooks';
import { browserOrder, kindLabel, showHidden, sortEntries } from '../browser/order';
import { formatRelativeTime, formatSize } from '../lib/format';
import type { PopHandle } from '../lib/dismiss';
import { Icon, KindIcon } from '../lib/icons';
import { useShortcut } from '../lib/keys';
import { toast } from '../lib/toast';
import { openSave } from '../save';
import { canSave } from '../save/photos';
import { openSearch } from '../search';
import { ShareButton } from '../share';
import { dropEditRequest } from '../viewers/edit/mode';
import { viewerFor } from '../viewers/registry';
import type { EditProps, ViewerAction, ViewerProps } from '../viewers/types';
import { IconSwipe } from './icons';
import { synthEntry } from './kind';
import { MoreMenu } from './more';
import { PathButton } from './path';
import { forgetPreloaded, preload } from './preload';
import { folderSiblings, sameTypeFilter, stepIndex, zipPrefix, zipToEntry } from './siblings';
import './viewer.css';

/** Horizontal travel, in px, that makes a touch swipe step to the next or previous file. */
export const SWIPE_MIN = 50;

const SAME_TYPE_KEY = 'serv:sameType';

function loadSameType(): boolean {
  try {
    return localStorage.getItem(SAME_TYPE_KEY) === '1';
  } catch {
    return false;
  }
}

const [sameType, setSameTypeSignal] = createSignal(loadSameType(), { ownedWrite: true });
export { sameType };

export function setSameType(on: boolean) {
  setSameTypeSignal(on);
  try {
    localStorage.setItem(SAME_TYPE_KEY, on ? '1' : '0');
  } catch {
    // storage blocked: the setting lasts for this page only
  }
}

/** Test hook: re-reads the persisted toggle and drops cached archive listings. */
export function resetViewer() {
  setSameTypeSignal(loadSameType());
  zipCache.clear();
}

// One level of an archive, per archive and prefix. Small: only the archives being stepped through.
const zipCache = new Map<string, ZipEntry[]>();
const ZIP_CAP = 8;

async function loadZip(archive: string, prefix: string, signal: AbortSignal): Promise<ZipEntry[]> {
  const k = `${archive}\n${prefix}`;
  const hit = zipCache.get(k);
  if (hit) return hit;
  const l = await zipList(archive, prefix || undefined, signal);
  zipCache.set(k, l.entries);
  while (zipCache.size > ZIP_CAP) {
    const oldest = zipCache.keys().next().value;
    if (oldest === undefined) break;
    zipCache.delete(oldest);
  }
  return l.entries;
}

/** The folder's listing, falling back to the hidden-inclusive one when the file is a dotfile. */
async function loadFolder(d: string, hidden: boolean, p: string, signal: AbortSignal): Promise<Listing> {
  const l = await list(d, { hidden }, signal);
  if (hidden || l.entries.some((e) => e.path === p)) return l;
  const h = await list(d, { hidden: true }, signal).catch(() => null);
  return h && h.entries.some((e) => e.path === p) ? h : l;
}

interface Loaded {
  /** Folder, or archive and prefix, the entries belong to. */
  scope: string;
  entries: Entry[];
  /** The caller's operations in that folder. Empty for an archive. */
  can: Op[];
}

/** The file viewer: chrome, sibling stepping, swipe, preload, and the kind's viewer. */
export function ViewerFrame() {
  let stage: HTMLElement | undefined;
  let mediaHost: HTMLDivElement | undefined;

  // ---- what is shown ----
  // A file entry inside an archive is shown from the zip; a folder entry (`pfx/`) is the archive
  // itself, whose viewer lists that folder. An empty entry is the archive root.
  const fileEntry = () => {
    const e = zipEntryParam();
    return e != null && e !== '' && !e.endsWith('/') ? e : null;
  };
  const archive = () => (fileEntry() != null ? path() : null);
  const currentPath = () => fileEntry() ?? path();
  const scope = createMemo(() => {
    const a = archive();
    return a != null ? `z\n${a}\n${zipPrefix(fileEntry() ?? '')}` : `f\n${dir()}`;
  });

  const [loaded, setLoaded] = createSignal<Loaded | null>(null, { ownedWrite: true });
  const req = createMemo(
    () => ({ sc: scope(), a: archive(), d: dir(), hidden: showHidden(), p: currentPath() }),
    { equals: (x, y) => x.sc === y.sc && x.hidden === y.hidden && x.p === y.p },
  );
  createEffect(req, ({ sc, a, d, hidden, p }) => {
    const ctrl = new AbortController();
    const done = (entries: Entry[], can: Op[] = []) => {
      if (!ctrl.signal.aborted) setLoaded({ scope: sc, entries, can });
    };
    const failed = (e: unknown) => {
      if (isAbort(e) || ctrl.signal.aborted) return;
      setLoaded({ scope: sc, entries: [], can: [] });
    };
    if (a != null) {
      loadZip(a, zipPrefix(p), ctrl.signal).then((z) => done(z.map(zipToEntry)), failed);
    } else if (single()) {
      // One file: the folder beside it is off limits, so there is no listing to ask for.
      // `current` comes from `info.file`.
    } else {
      const hit = listings.get(d, hidden);
      if (hit && hit.entries.some((e) => e.path === p)) done(hit.entries, hit.can);
      else loadFolder(d, hidden, p, ctrl.signal).then((l) => done(l.entries, l.can), failed);
    }
    return () => ctrl.abort();
  });

  const entries = createMemo(() => {
    const l = loaded();
    return l && l.scope === scope() ? l.entries : null;
  });

  // The file's size and mtime come from `info.file`, since there is no listing to read them from.
  if (single()) info().catch(() => {});

  const current = createMemo<Entry>(() => {
    const p = currentPath();
    const found = entries()?.find((e) => e.path === p);
    if (found) return found;
    const f = single() && archive() == null ? currentInfo()?.file : null;
    if (f && f.path === p) return f;
    return synthEntry(p);
  });

  const allSiblings = createMemo<Entry[]>(() => {
    const es = entries();
    const cur = current();
    if (!es) return [cur];
    const files =
      archive() != null
        ? sortEntries(es, browserOrder().sort).filter((e) => !e.isDir)
        : folderSiblings(es, browserOrder(), cur.path);
    return files.some((e) => e.path === cur.path) ? files : [cur];
  });
  const siblings = createMemo(() => sameTypeFilter(allSiblings(), current(), sameType()));
  const index = createMemo(() => siblings().findIndex((e) => e.path === current().path));

  const srcFor = (e: Entry) => {
    const a = archive();
    return a != null ? zipEntryUrl(a, e.path) : rawUrl(e.path);
  };
  const urlFor = (e: Entry) => {
    const a = archive();
    return a != null ? viewUrl(a, e.path) : viewUrl(e.path);
  };
  const src = createMemo(() => srcFor(current()));
  const downloadHref = () => (archive() != null ? src() : src() + '?download');

  // Where the file is, without its own name: the folders above it and, for an archive entry, the
  // archive and the folders inside it.
  const place = createMemo<Crumb[]>(() => {
    const above = single() ? [] : crumbs(dir());
    const a = archive();
    if (a == null) return above;
    const inside = zipPrefix(fileEntry() ?? '').split('/').filter(Boolean);
    return [
      ...above,
      { name: a.slice(a.lastIndexOf('/') + 1), href: viewUrl(a) },
      ...inside.map((name, i) => ({ name, href: viewUrl(a, inside.slice(0, i + 1).join('/') + '/') })),
    ];
  });

  // ---- editing ----
  // An Edit asked for one file must never open the editor on a later open of it.
  createEffect(currentPath, (p) => dropEditRequest(p));
  onCleanup(() => dropEditRequest());

  // An editor with unsaved changes locks the frame: stepping, closing and in-app navigation say so
  // and do nothing. Browser Back and Forward are not intercepted.
  const [dirty, setDirty] = createSignal(false, { ownedWrite: true });
  const locked = () => {
    if (!dirty()) return false;
    toast('Save or discard your changes first.');
    return true;
  };
  createEffect(dirty, (d) => {
    if (!d) return;
    setNavGuard(() => !locked());
    return () => setNavGuard(null);
  });
  onCleanup(() => setNavGuard(null));

  const editable = (): EditProps | undefined => {
    const max = currentInfo()?.maxEdit;
    const e = current();
    if (max == null || archive() != null || single() || e.isDir || e.isSymlink) return undefined;
    if (!entries() || !loaded()?.can.includes('edit')) return undefined;
    return {
      maxBytes: max,
      setDirty: (d) => {
        setDirty(d);
      },
      onSaved: (saved) => {
        const dirPath = dir();
        invalidate(dirPath);
        forgetPreloaded(rawUrl(saved.path));
        setLoaded((l) => (l ? { ...l, entries: l.entries.map((x) => (x.path === saved.path ? saved : x)) } : l));
        void browserHandle()?.refresh();
      },
    };
  };
  // Ask for the server's limits once the viewer is up; until they arrive nothing is editable.
  if (!single()) info().catch(() => {});

  // ---- navigation ----
  const step = (delta: number) => {
    if (locked()) return;
    const sibs = siblings();
    const n = sibs.length;
    if (n <= 1) return;
    const { index: j, wrapped } = stepIndex(Math.max(0, index()), delta, n);
    if (wrapped) toast(delta > 0 ? 'Back to the first file' : 'Back to the last file', { timeout: 1500 });
    navigate(urlFor(sibs[j]));
  };
  // Chrome that moves between files or back to the folder. A single file has no folder and no
  // siblings, but an archive entry still steps and closes inside its zip.
  const nav = () => !single() || archive() != null;
  const close = () => {
    if (!nav() || locked()) return;
    const a = archive();
    // A zip entry closes to its archive; a file closes to its folder with the file selected.
    if (a != null) navigate(viewUrl(a));
    else navigate(browseUrl(dir()) + '#' + encodeURIComponent(current().name));
  };

  useShortcut('ArrowLeft', () => step(-1), { scope: 'viewer' });
  useShortcut('ArrowRight', () => step(1), { scope: 'viewer' });
  useShortcut('Escape', close, { scope: 'viewer' });

  // ---- swipe ----
  // Window listeners run after the viewer's own handlers, delegated or not, so a viewer that
  // called preventDefault (pan, zoom, scrub) is seen here.
  let swipe: { id: number; x: number; y: number; dead: boolean } | null = null;
  const inStage = (e: Event) => !!stage && e.target instanceof Node && stage.contains(e.target);
  const onDown = (e: PointerEvent) => {
    if (e.pointerType !== 'touch' || !inStage(e)) return;
    swipe = { id: e.pointerId, x: e.clientX, y: e.clientY, dead: e.defaultPrevented };
  };
  const onMove = (e: PointerEvent) => {
    if (swipe && e.pointerId === swipe.id && e.defaultPrevented) swipe.dead = true;
  };
  const onUp = (e: PointerEvent) => {
    const s = swipe;
    if (!s || e.pointerId !== s.id) return;
    swipe = null;
    if (s.dead || e.defaultPrevented) return;
    const dx = e.clientX - s.x;
    const dy = e.clientY - s.y;
    if (Math.abs(dx) >= SWIPE_MIN && Math.abs(dx) > Math.abs(dy)) step(dx < 0 ? 1 : -1);
  };
  const onCancel = () => {
    swipe = null;
  };
  window.addEventListener('pointerdown', onDown);
  window.addEventListener('pointermove', onMove);
  window.addEventListener('pointerup', onUp);
  window.addEventListener('pointercancel', onCancel);
  onCleanup(() => {
    window.removeEventListener('pointerdown', onDown);
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', onUp);
    window.removeEventListener('pointercancel', onCancel);
  });

  const [hint, setHint] = createSignal(true, { ownedWrite: true });
  const hintTimer = setTimeout(() => setHint(false), 3000);
  onCleanup(() => clearTimeout(hintTimer));

  // ---- preload: the next sibling, then the previous one ----
  createEffect(
    () => {
      const sibs = siblings();
      const i = index();
      if (sibs.length <= 1 || i < 0) return null;
      const next = sibs[(i + 1) % sibs.length];
      const prev = sibs[(i - 1 + sibs.length) % sibs.length];
      return {
        next: { e: next, src: srcFor(next) },
        prev: prev === next ? null : { e: prev, src: srcFor(prev) },
      };
    },
    (t) => {
      if (!t || !mediaHost) return;
      const host = mediaHost;
      host.replaceChildren();
      let live = true;
      const { next, prev } = t;
      preload(next.e, next.src, host).then(() => {
        if (live && prev) preload(prev.e, prev.src, host);
      });
      return () => {
        live = false;
      };
    },
  );

  // ---- the viewer ----
  const Viewer = dynamic(() => viewerFor(current().kind)) as Component<ViewerProps>;
  const component = () => viewerFor(current().kind);

  // Actions belong to the viewer component that set them; a different viewer starts with none.
  const [acts, setActs] = createSignal<{ c: Component<ViewerProps>; list: ViewerAction[] }>(
    { c: untrack(component), list: [] },
    { ownedWrite: true },
  );
  const setActions = (list: ViewerAction[]) => setActs({ c: untrack(component), list });
  const actions = createMemo(() => (acts().c === component() ? acts().list : []));

  createEffect(actions, (list) => {
    const offs = runWithOwner(null, () =>
      list.filter((a) => a.key).map((a) => useShortcut(a.key as string, () => a.run(), { scope: 'viewer' })),
    );
    return () => offs?.forEach((off) => off());
  });

  /** Save to Photos for the shown file, absent where it can't go to the share sheet. */
  const save = (): (() => void) | undefined => {
    if (current().isDir || !canSave(current().name)) return undefined;
    return () => {
      // A video left playing could end during the load, and autoplay's step closes the dialog.
      stage?.querySelector('video')?.pause();
      const { name, size, mtime } = current();
      const url = downloadHref();
      openSave({
        items: [{ name, url: src(), size, mtime }],
        download: () => startDownload({ method: 'GET', url }, name),
      });
    };
  };

  let share: PopHandle | undefined;

  /** Under the name when there is no path to show there: a single shared file. */
  const metaLine = () => {
    const e = current();
    const parts: string[] = [];
    if (e.size > 0) parts.push(formatSize(e.size));
    parts.push(kindLabel(e));
    if (e.mtime > 0) parts.push('Modified ' + formatRelativeTime(e.mtime));
    return parts.join(' · ');
  };
  const position = () => {
    const n = siblings().length;
    return `${Math.max(0, index()) + 1} / ${n}`;
  };

  return (
    <div class="vframe vw" role="dialog" aria-label={`Viewer: ${current().name}`} data-viewer-frame>
      <div class="vtop">
        <Show
          when={nav()}
          fallback={
            <span class="brand">
              <BrandMark />
            </span>
          }
        >
          <button class="ibtn" aria-label="Close viewer (Esc)" title="Close (Esc)" onClick={close}>
            <Icon name="close" />
          </button>
        </Show>
        <div class="vname">
          <KindIcon kind={current().kind} />
          <div class="vname-t">
            <b data-name title={current().name}>
              {current().name}
            </b>
            <Show when={nav()} fallback={<small>{metaLine()}</small>}>
              <Breadcrumbs class="vpath" items={place()} home={!single()} />
              <PathButton items={place()} home={!single()} name={current().name} />
            </Show>
          </div>
        </div>
        <Show when={nav()}>
          <div class="vpos" role="group" aria-label="Position">
            <button class="ibtn" aria-label="Previous file (←)" title="Previous (←)" onClick={() => step(-1)}>
              <Icon name="chl" />
            </button>
            <span aria-live="polite" data-pos>
              {position()}
            </span>
            <button class="ibtn" aria-label="Next file (→)" title="Next (→)" onClick={() => step(1)}>
              <Icon name="chr" />
            </button>
          </div>
        </Show>
        {/* At phone width the bar keeps only `⋯`, whose menu then lists the rest. */}
        <div class="vacts">
          <For each={actions()}>
            {(a) => (
              <button
                class={a.icon ? 'ibtn' : 'ibtn lbl'}
                aria-label={a.label}
                title={a.key ? `${a.label} (${a.key})` : a.label}
                aria-pressed={a.active === undefined ? undefined : a.active ? 'true' : 'false'}
                data-action={a.id}
                onClick={() => a.run()}
              >
                {a.icon ?? a.label}
              </button>
            )}
          </For>
          <Show when={!single()}>
            <button class="ibtn" aria-label="Search this folder" title="Search this folder (/)" onClick={() => openSearch()}>
              <Icon name="search" />
            </button>
          </Show>
          <ShareButton handle={(h) => (share = h)} />
          <a class="ibtn" href={downloadHref()} download={current().name} aria-label="Download" title="Download">
            <Icon name="download" />
          </a>
          <Show when={save()}>
            {(run) => (
              <button
                type="button"
                class="ibtn"
                aria-label="Save to Photos"
                title="Save to Photos"
                data-action="save-photos"
                onClick={() => run()()}
              >
                <Icon name="savephoto" />
              </button>
            )}
          </Show>
          <MoreMenu
            entry={current()}
            src={src()}
            download={downloadHref()}
            save={save()}
            actions={actions()}
            search={!single()}
            stepping={nav()}
            sameType={sameType()}
            setSameType={setSameType}
            checksum={archive() == null && !current().isDir}
            onShare={(from) => share?.toggle(from)}
          />
        </div>
      </div>
      <div class="vstage" ref={(el) => (stage = el)}>
        <div class="vmain">
          <Loading fallback={<div class="vload" aria-busy="true" />}>
            <Viewer
              entry={current()}
              src={src()}
              siblings={siblings()}
              // A single file has no listing, so there is nothing to wait for.
              pending={!entries() && !(single() && archive() == null)}
              onEnded={() => step(1)}
              setActions={setActions}
              edit={editable()}
            />
          </Loading>
          <Show when={siblings().length > 1}>
            <button class="edge l" aria-label="Previous file" onClick={() => step(-1)}>
              <Icon name="chl" />
            </button>
            <button class="edge r" aria-label="Next file" onClick={() => step(1)}>
              <Icon name="chr" />
            </button>
            <Show when={hint()}>
              <div class="swipe" role="status">
                <IconSwipe />
                Swipe to switch files
              </div>
            </Show>
          </Show>
        </div>
      </div>
      <div class="vpreload" hidden ref={(el) => (mediaHost = el)} />
    </div>
  );
}
