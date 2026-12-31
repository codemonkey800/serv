import { For, Show } from '@solidjs/web';
import { onSettled } from 'solid-js';
import { currentInfo, info } from '../api/info';
import type { Entry } from '../api/types';
import { Browser } from '../browser';
import { Icon } from '../lib/icons';
import { ToastHost } from '../lib/toast';
import { SaveHost } from '../save';
import { openSearch, SearchPalette } from '../search';
import { ShareMenu } from '../share';
import { ViewerFrame } from '../viewer';
import { WriteLayer } from '../write';
import { Account, BrandMark, setFolderHeader, ThemeToggle } from './chrome';
import { Breadcrumbs, crumbs } from './crumbs';
import { browseUrl, mode, path, startRouter, viewUrl } from './router';
import { single } from './single';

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

function Header() {
  let el: HTMLElement | undefined;
  onSettled(() => {
    setFolderHeader(el!);
    return () => setFolderHeader(null);
  });
  return (
    <header class="hdr" ref={(e) => (el = e)}>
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
          <Breadcrumbs items={crumbs(path())} home current />
          <SearchTrigger />
        </Show>
        <div class="actions">
          <span class="sep hide-sm" />
          <Account />
          <ThemeToggle />
          {/* Off the file's viewer there is nothing to share or download. */}
          <Show when={!single()}>
            <ShareMenu />
          </Show>
        </div>
      </div>
    </header>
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
      {/* The viewer brings its own header, so a file being viewed has one bar, not two. */}
      <Show when={mode() !== 'view' || stray()}>
        <Header />
      </Show>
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
      {/* After <main>, so its scrim covers the viewer. */}
      <SaveHost />
      <ToastHost />
    </div>
  );
}
