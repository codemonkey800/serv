import { For, Show } from '@solidjs/web';
import { onSettled } from 'solid-js';
import { currentInfo, info } from '../api/info';
import { currentNext, signInHref } from '../api/signin';
import type { Entry } from '../api/types';
import { Browser } from '../browser';
import { Icon, type IconName } from '../lib/icons';
import { ToastHost } from '../lib/toast';
import { openSearch, SearchPalette } from '../search';
import { ShareMenu } from '../share';
import { ViewerFrame } from '../viewer';
import { WriteLayer } from '../write';
import { browseUrl, mode, path, startRouter, viewUrl } from './router';
import { single } from './single';
import { theme } from './theme';

interface Crumb {
  name: string;
  /** Where the crumb links: a folder, or the viewed file for the last one in view mode. */
  href: string;
}

/** Folders from the root to the current location. In view mode the file itself is the last one. */
export function crumbs(p: string): Crumb[] {
  const segs = p.split('/').filter(Boolean);
  const isFile = !p.endsWith('/');
  return segs.map((name, i) => {
    const full = '/' + segs.slice(0, i + 1).join('/');
    const last = isFile && i === segs.length - 1;
    return { name, href: last ? viewUrl(full) : browseUrl(full) };
  });
}

const THEME_ICON: Record<string, IconName> = { system: 'monitor', light: 'sun', dark: 'moon' };

function Breadcrumbs() {
  // One file: just its name. `/` is the raw file, so there is no root to link back to.
  const parts = () => (single() ? crumbs(path()).slice(-1) : crumbs(path()));
  return (
    <nav class="crumbs" aria-label="Breadcrumb">
      <Show when={!single()}>
        <a href={browseUrl('/')} aria-label="Root" aria-current={parts().length ? undefined : 'page'}>
          <Icon name="home" />
        </a>
      </Show>
      <For each={parts()}>
        {(c, i) => (
          <>
            <Show when={!single()}>
              <Icon name="chr" />
            </Show>
            <a
              href={c.href}
              class={i() === parts().length - 1 ? 'cur' : undefined}
              aria-current={i() === parts().length - 1 ? 'page' : undefined}
            >
              {c.name}
            </a>
          </>
        )}
      </For>
    </nav>
  );
}

/**
 * The header's label: `--title`, else `serv`. Until info loads it is the page's own `<title>`,
 * which the server wrote from the same flag, so the label never changes after load.
 */
export function brandLabel(): string {
  return currentInfo()?.title ?? (document.title || 'serv');
}

function BrandMark() {
  return (
    <>
      <svg viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">
        <rect width="24" height="24" rx="6" fill="#7c3aed" />
        <path d="M5 16a7 7 0 0 1 14 0z" fill="#fff" />
        <rect x="4" y="16.5" width="16" height="2" rx="1" fill="#fff" />
        <circle cx="12" cy="7.6" r="1.3" fill="#fff" />
      </svg>
      <span title={currentInfo()?.title}>{brandLabel()}</span>
    </>
  );
}

/**
 * "Sign in" for a caller who could sign in, the signed-in name for one who has. Neither when serv
 * has no users. A real navigation: `/__serv` URLs are left to the browser, and `next` follows the route.
 */
function Account() {
  return (
    <>
      <Show when={currentInfo()?.signIn}>
        {(signIn) => (
          <a class="btn" href={signInHref(signIn(), currentNext())} aria-label="Sign in">
            <Icon name="log-in" />
            <span class="hide-sm">Sign in</span>
          </a>
        )}
      </Show>
      <Show when={currentInfo()?.user}>
        {(user) => (
          <span class="who" title={`Signed in as ${user()}`} aria-label={`Signed in as ${user()}`}>
            <Icon name="user" />
            <span class="who-n">{user()}</span>
          </span>
        )}
      </Show>
    </>
  );
}

function ThemeToggle() {
  const t = theme();
  return (
    <button
      class="ibtn"
      aria-label={`Theme: ${t.mode()}`}
      title={`Theme: ${t.mode()} (click to change)`}
      onClick={t.cycle}
    >
      <Icon name={THEME_ICON[t.mode()]} />
    </button>
  );
}

/** Opens the search palette; the label and hint drop away at mobile width, leaving the icon. */
function SearchTrigger() {
  return (
    <button
      class="btn search-trigger"
      aria-label="Search this folder"
      title="Search this folder (/)"
      onClick={() => openSearch()}
    >
      <Icon name="search" />
      <span class="hide-sm">Search this folder</span>
      <kbd class="hide-sm">/</kbd>
    </button>
  );
}

/**
 * The served file, in single-file mode, when the route is anywhere but its viewer. A relative
 * Markdown link can lead there (`docs/`, `other.md`), and nothing but the one file exists.
 * `null` in folder mode, on the file's viewer, and until `info` says which file is served.
 */
export function stray(): Entry | null {
  if (!single()) return null;
  const f = currentInfo()?.file;
  if (!f) return null;
  return mode() === 'view' && path() === f.path ? null : f;
}

/** The page for a route outside the one shared file, with the way back to the file. */
function SharingOnly(props: { file: Entry }) {
  return (
    <div class="stray" data-stray>
      <h2>
        serv is sharing only <span class="stray-name">{props.file.name}</span>
      </h2>
      <p>Nothing else in its folder is available.</p>
      <a class="btn pri" href={viewUrl(props.file.path)}>
        Back to {props.file.name}
      </a>
    </div>
  );
}

export function App() {
  onSettled(() => {
    const stop = startRouter();
    // Info is fetched once; WriteLayer and others read it reactively.
    info().catch(() => {});
    return stop;
  });
  return (
    <div class="app">
      <header class="hdr">
        <div class="hdr-top">
          <Show
            when={!single()}
            fallback={
              <span class="brand">
                <BrandMark />
              </span>
            }
          >
            <a class="brand" href={browseUrl('/')}>
              <BrandMark />
            </a>
          </Show>
          <Show when={!stray()}>
            <Breadcrumbs />
          </Show>
          <Show when={!single()}>
            <SearchTrigger />
          </Show>
          <div class="actions">
            <span class="sep hide-sm" />
            <Account />
            <ThemeToggle />
            {/* Off the file's viewer there is nothing to share or download. */}
            <Show when={!stray()}>
              <ShareMenu />
            </Show>
          </div>
        </div>
      </header>
      <main class="main">
        <Show
          when={stray()}
          fallback={
            <>
              <Show when={!single()}>
                <Browser />
              </Show>
              <Show when={mode() === 'view'}>
                <ViewerFrame />
              </Show>
            </>
          }
        >
          {(f) => <SharingOnly file={f()} />}
        </Show>
      </main>
      <Show when={!single()}>
        <SearchPalette />
        <WriteLayer />
      </Show>
      <ToastHost />
    </div>
  );
}
