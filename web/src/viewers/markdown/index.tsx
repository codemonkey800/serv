import { Show } from '@solidjs/web';
import { createEffect, createSignal, onCleanup } from 'solid-js';
import { isAbort } from '../../api/error';
import { navigate } from '../../app/router';
import { resolvedTheme } from '../../app/theme';
import { formatSize } from '../../lib/format';
import { escapeHtml, highlight } from '../../lib/highlight';
import { Icon } from '../../lib/icons';
import { toast } from '../../lib/toast';
import { copyText } from '../../share';
import { preloadedText } from '../../viewer/preload';
import Fallback from '../fallback';
import type { ViewerProps } from '../types';
import { IconCode } from './icons';
import { drawDiagrams } from './mermaid';
import { ID_PREFIX, docBase, renderMarkdown } from './render';
import './markdown.css';

/** Persisted Rendered / Raw choice. */
export const RAW_KEY = 'serv:md-raw';
/** Files over this open raw, with a notice, and can't switch to rendered. */
export const RAW_ONLY_BYTES = 5 * 1024 * 1024;
/** Files over this are fetched with a Range header for their first 10 MB. */
export const FETCH_MAX = 10 * 1024 * 1024;
/** Raw sources over this skip highlighting. */
const HIGHLIGHT_MAX = 1024 * 1024;

interface Loaded {
  src: string;
  text: string;
  truncated: boolean;
}

async function loadText(src: string, size: number, signal: AbortSignal): Promise<Omit<Loaded, 'src'>> {
  const big = size > FETCH_MAX;
  const pre = big ? undefined : preloadedText(src);
  if (pre) {
    try {
      return { text: await pre, truncated: false };
    } catch {
      // The preload failed; fetch it here.
    }
  }
  const res = await fetch(src, { signal, headers: big ? { Range: `bytes=0-${FETCH_MAX - 1}` } : undefined });
  if (!res.ok) throw new Error(`status ${res.status}`);
  let text = await res.text();
  // Zip entries ignore Range, so the cap is applied here too.
  const capped = text.length > FETCH_MAX;
  if (capped) text = text.slice(0, FETCH_MAX);
  return { text, truncated: big || capped };
}

function loadRaw(): boolean {
  try {
    return localStorage.getItem(RAW_KEY) === '1';
  } catch {
    return false;
  }
}

function saveRaw(on: boolean) {
  try {
    localStorage.setItem(RAW_KEY, on ? '1' : '0');
  } catch {
    // storage blocked
  }
}

function countLines(s: string): number {
  if (!s) return 0;
  let n = 1;
  for (let i = s.indexOf('\n'); i !== -1; i = s.indexOf('\n', i + 1)) n++;
  return s.endsWith('\n') ? n - 1 : n;
}

/** The element a `#slug` points at. Content ids carry DOMPurify's prefix. */
function target(root: HTMLElement, hash: string): HTMLElement | null {
  let id = hash.replace(/^#/, '');
  if (!id) return null;
  try {
    id = decodeURIComponent(id);
  } catch {
    // keep it as written
  }
  const all = root.querySelectorAll<HTMLElement>('[id]');
  for (const el of all) if (el.id === ID_PREFIX + id || el.id === id) return el;
  return null;
}

/**
 * Markdown viewer: GitHub-flavored rendering with highlighted fences, Mermaid diagrams drawn on
 * demand, and a persisted Raw toggle that shows the highlighted source.
 */
export default function MarkdownViewer(props: ViewerProps) {
  const [loaded, setLoaded] = createSignal<Loaded | null>(null, { ownedWrite: true });
  const [failed, setFailed] = createSignal<string | null>(null, { ownedWrite: true });
  const [rawPref, setRawPref] = createSignal(loadRaw(), { ownedWrite: true });
  const [rawHtml, setRawHtml] = createSignal<{ text: string; html: string } | null>(null, { ownedWrite: true });
  // Bumped each time the article gets new content, so fences and diagrams are drawn for it.
  const [doc, setDoc] = createSignal<{ n: number; text: string } | null>(null, { ownedWrite: true });
  let article: HTMLElement | undefined;
  let renderedText: string | null = null;

  const current = () => {
    const l = loaded();
    return l && l.src === props.src ? l : null;
  };
  const tooBig = () => props.entry.size > RAW_ONLY_BYTES || (current()?.text.length ?? 0) > RAW_ONLY_BYTES;
  const raw = () => tooBig() || rawPref();

  createEffect(
    () => ({ src: props.src, size: props.entry.size }),
    ({ src, size }) => {
      const ctrl = new AbortController();
      setFailed(null);
      loadText(src, size, ctrl.signal).then(
        (r) => {
          if (!ctrl.signal.aborted) setLoaded({ src, ...r });
        },
        (e) => {
          if (isAbort(e) || ctrl.signal.aborted) return;
          setFailed(src);
        },
      );
      return () => ctrl.abort();
    },
  );

  const scrollToHash = (hash: string) => {
    if (!article || /^#L\d/.test(hash)) return;
    target(article, hash)?.scrollIntoView?.({ block: 'start' });
  };

  // Render the document when it's shown. Switching to raw and back keeps what was rendered.
  createEffect(
    () => {
      const l = current();
      return l && !raw() ? { text: l.text, src: l.src } : null;
    },
    (d) => {
      if (!d || !article) return;
      if (renderedText !== d.text) {
        renderedText = d.text;
        article.replaceChildren(renderMarkdown(d.text, docBase(props.entry.path, d.src)));
        setDoc((p) => ({ n: (p?.n ?? 0) + 1, text: d.text }));
      }
      scrollToHash(location.hash);
    },
  );

  // Highlight fences and draw diagrams, and again when the theme changes.
  createEffect(
    () => ({ d: doc(), theme: resolvedTheme() }),
    ({ d, theme }) => {
      if (!d || !article) return;
      let stale = false;
      const root = article;
      for (const pre of root.querySelectorAll<HTMLElement>('pre.fence[data-lang]')) {
        const code = pre.querySelector('code');
        if (!code) continue;
        const src = (code.textContent ?? '').replace(/\n$/, '');
        highlight(src, pre.dataset.lang ?? null, theme).then(
          (html) => {
            if (!stale && code.isConnected) code.innerHTML = html;
          },
          () => {},
        );
      }
      drawDiagrams(root, theme, () => stale).catch(() => {});
      return () => {
        stale = true;
      };
    },
  );

  // Highlighted source for the raw view.
  createEffect(
    () => {
      const l = current();
      return { text: l && raw() ? l.text : null, theme: resolvedTheme() };
    },
    ({ text, theme }) => {
      if (text == null) return;
      if (text.length > HIGHLIGHT_MAX) {
        setRawHtml({ text, html: escapeHtml(text) });
        return;
      }
      let stale = false;
      highlight(text, 'markdown', theme).then(
        (html) => {
          if (!stale) setRawHtml({ text, html });
        },
        () => {},
      );
      return () => {
        stale = true;
      };
    },
  );
  const rawView = () => {
    const l = current();
    if (!l) return '';
    const h = rawHtml();
    return h && h.text === l.text ? h.html : escapeHtml(l.text);
  };

  const onHash = () => scrollToHash(location.hash);
  window.addEventListener('hashchange', onHash);
  onCleanup(() => window.removeEventListener('hashchange', onHash));

  const onArticleClick = (e: MouseEvent) => {
    const a = (e.target as Element | null)?.closest?.('a');
    if (!a || !article?.contains(a)) return;
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const href = a.getAttribute('href') ?? '';
    if (a.hasAttribute('data-hash')) {
      e.preventDefault();
      const el = target(article, href);
      if (!el) return;
      history.pushState(history.state, '', location.pathname + location.search + href);
      el.scrollIntoView?.({ block: 'start' });
    } else if (a.hasAttribute('data-internal')) {
      e.preventDefault();
      navigate(href);
    }
  };

  const setRaw = (on: boolean) => {
    if (tooBig()) return;
    setRawPref(on);
    saveRaw(on);
  };

  const copySource = async () => {
    const l = current();
    if (!l) return;
    toast((await copyText(l.text)) ? 'Copied the source' : "Couldn't copy", { kind: 'info' });
  };

  const meta = () => {
    const n = countLines(current()?.text ?? '');
    return `${formatSize(props.entry.size)} · ${n.toLocaleString()} ${n === 1 ? 'line' : 'lines'}`;
  };

  return (
    <Show
      when={failed() !== props.src}
      fallback={<Fallback {...props} reason={`Couldn't load ${props.entry.name}`} detail="Try again, or download the file." />}
    >
      <div class="mdv" data-viewer="markdown" data-raw={raw() ? '' : undefined}>
        <div class="dtool">
          <div class="seg" role="group" aria-label="Markdown view">
            <button
              aria-pressed={raw() ? 'false' : 'true'}
              data-action="rendered"
              disabled={tooBig()}
              title={tooBig() ? 'Files over 5 MB open as raw source' : undefined}
              onClick={() => setRaw(false)}
            >
              Rendered
            </button>
            <button aria-pressed={raw() ? 'true' : 'false'} data-action="raw" onClick={() => setRaw(true)}>
              <IconCode />
              Raw
            </button>
          </div>
          <span class="sp" />
          <Show when={current()}>
            <span class="meta">{meta()}</span>
          </Show>
          <button class="ibtn" aria-label="Copy source" title="Copy source" data-action="copy" disabled={!current()} onClick={copySource}>
            <Icon name="copy" />
          </button>
        </div>
        <Show when={tooBig()}>
          <div class="note" data-big>
            <Icon name="alert" />
            <span>This file is over {formatSize(RAW_ONLY_BYTES)}, so it opens as raw source.</span>
          </div>
        </Show>
        <Show when={current()?.truncated}>
          <div class="note" data-truncated>
            <Icon name="alert" />
            <span>
              Showing the first {formatSize(FETCH_MAX)} of {formatSize(props.entry.size)}.{' '}
              <a href={props.src} download={props.entry.name}>
                Download
              </a>{' '}
              the file to see all of it.
            </span>
          </div>
        </Show>
        <div class="mdmain">
          <article
            class="md"
            ref={(el) => (article = el)}
            hidden={raw() || !current()}
            onClick={onArticleClick}
            aria-label={props.entry.name}
          />
          <Show when={raw() && current()}>
            <pre class="mdraw" aria-label="Markdown source" innerHTML={rawView()} />
          </Show>
        </div>
      </div>
    </Show>
  );
}
