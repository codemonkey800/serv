import { For, Show } from '@solidjs/web';
import { onSettled } from 'solid-js';
import { info } from '../api/info';
import { Browser } from '../browser';
import { Icon, type IconName } from '../lib/icons';
import { ToastHost } from '../lib/toast';
import { openSearch, SearchPalette } from '../search';
import { ShareMenu } from '../share';
import { ViewerFrame } from '../viewer';
import { WriteLayer } from '../write';
import { browseUrl, mode, path, startRouter, viewUrl } from './router';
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
  const parts = () => crumbs(path());
  return (
    <nav class="crumbs" aria-label="Breadcrumb">
      <a href={browseUrl('/')} aria-label="Root" aria-current={parts().length ? undefined : 'page'}>
        <Icon name="home" />
      </a>
      <For each={parts()}>
        {(c, i) => (
          <>
            <Icon name="chr" />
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
          <a class="brand" href={browseUrl('/')}>
            <svg viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">
              <rect width="24" height="24" rx="5" fill="var(--c-text)" />
              <path
                d="M7.5 8l4 4-4 4M13 16.5h4"
                fill="none"
                stroke="var(--c-bg)"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
              />
            </svg>
            <span>serv</span>
          </a>
          <Breadcrumbs />
          <div class="actions">
            <span class="sep hide-sm" />
            <SearchTrigger />
            <ThemeToggle />
            <ShareMenu />
          </div>
        </div>
      </header>
      <main class="main">
        <Browser />
        <Show when={mode() === 'view'}>
          <ViewerFrame />
        </Show>
      </main>
      <SearchPalette />
      <WriteLayer />
      <ToastHost />
    </div>
  );
}
