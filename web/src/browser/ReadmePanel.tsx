import { Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal } from 'solid-js';
import { isAbort } from '../api/error';
import { stripPrefix } from '../app/prefix';
import { browseUrl, navigate, parseLocation, rawUrl, viewUrl } from '../app/router';
import { resolvedTheme } from '../app/theme';
import { formatSize } from '../lib/format';
import { Icon, KindIcon } from '../lib/icons';
import { loadReadme, readmeOpen, ReadmeTooLarge, setReadmeOpen, type Readme } from './readme';

type Article = typeof import('../viewers/markdown/article');

interface Loaded {
  key: string;
  text: string;
}

type Problem = { key: string; kind: 'large'; size: number } | { key: string; kind: 'failed' };

const keyOf = (r: Readme) => `${r.entry.path}|${r.entry.size}|${r.entry.mtime}`;

/**
 * A folder's README, below its listing. Markdown goes through the Markdown viewer's renderer and
 * sanitizer; plain READMEs are set as text. Loads only while open and `active`, and never renders
 * anything it didn't get from the listing's own entry.
 */
export default function ReadmePanel(props: {
  readme: Readme;
  active: boolean;
  /** Paths of the listing's folders, without trailing slashes. A slash-less link to one opens it. */
  dirs?: ReadonlySet<string>;
  /** Called just before a link opens a file in the viewer. */
  onOpenFile?: () => void;
}) {
  const [loaded, setLoaded] = createSignal<Loaded | null>(null, { ownedWrite: true });
  const [problem, setProblem] = createSignal<Problem | null>(null, { ownedWrite: true });
  let article: HTMLElement | undefined;
  let plain: HTMLElement | undefined;
  let art: Article | undefined;
  // The load key whose Markdown is in the current article, so a theme change doesn't render it
  // again. A signal: the body stays on its loading note until the first render lands.
  const [renderedKey, setRenderedKey] = createSignal<string | null>(null, { ownedWrite: true });

  const entry = () => props.readme.entry;
  const current = () => {
    const l = loaded();
    return l && l.key === keyOf(props.readme) ? l : null;
  };
  const issue = () => {
    const p = problem();
    return p && p.key === keyOf(props.readme) ? p : null;
  };

  // Fetch when open and active; again when the file changes. Collapsed or inactive: no request.
  createEffect(
    () => (readmeOpen() && props.active ? keyOf(props.readme) : ''),
    (key) => {
      if (!key) return;
      const ctrl = new AbortController();
      loadReadme(entry(), ctrl.signal).then(
        (text) => {
          if (ctrl.signal.aborted) return;
          setProblem(null);
          // The same file again (a refresh, or the cache after the viewer closed) changes nothing.
          if (loaded()?.key !== key) setLoaded({ key, text });
        },
        (e) => {
          if (isAbort(e) || ctrl.signal.aborted) return;
          setLoaded(null);
          setProblem(e instanceof ReadmeTooLarge ? { key, kind: 'large', size: e.size } : { key, kind: 'failed' });
        },
      );
      return () => ctrl.abort();
    },
  );

  // Markdown: render once per load, then highlight and draw diagrams, again when the theme changes.
  // Keyed on a string memo, which only changes with the file or theme: a new readme object for the
  // same file doesn't run it again (an effect re-runs on every recompute, equal value or not).
  const articleKey = createMemo(() => {
    const l = current();
    return l && props.readme.format === 'markdown' ? `${resolvedTheme()}\n${l.key}` : '';
  });
  createEffect(
    articleKey,
    (k) => {
      const l = current();
      const el = article;
      if (!k || !l || !el) return;
      const theme = k.slice(0, k.indexOf('\n')) as 'light' | 'dark';
      let stale = false;
      import('../viewers/markdown/article')
        .then((a) => {
          if (stale || !el.isConnected) return;
          art = a;
          if (renderedKey() !== l.key) {
            el.replaceChildren(a.renderMarkdown(l.text, a.docBase(entry().path, rawUrl(entry().path))));
            setRenderedKey(l.key);
          }
          a.enhance(el, theme, () => stale);
        })
        .catch(() => {
          // The chunk didn't load, or rendering threw: say so, and offer the viewer.
          if (stale) return;
          setLoaded(null);
          setProblem({ key: l.key, kind: 'failed' });
        });
      return () => {
        stale = true;
      };
    },
  );

  // Plain text is never parsed as HTML or Markdown.
  createEffect(
    () => ({ l: current(), md: props.readme.format === 'markdown' }),
    ({ l, md }) => {
      if (l && !md && plain) plain.textContent = l.text;
    },
  );

  const onClick = (e: MouseEvent) => {
    if (!article || !art) return;
    const link = art.articleLink(e, article);
    if (!link) return;
    e.preventDefault();
    // In browse mode the URL hash means "select this entry", so a heading link only scrolls.
    if (link.kind === 'hash') {
      art.hashTarget(article, link.href)?.scrollIntoView?.({ block: 'start' });
      return;
    }
    // The renderer can't tell `docs` from a file, so a link to one of this listing's folders
    // that lacks the slash is sent to the browser, not the viewer.
    const u = new URL(link.href, location.href);
    const r = parseLocation(stripPrefix(u.pathname), u.search, u.hash);
    let href = link.href;
    if (r.mode === 'view' && r.entry == null && props.dirs?.has(r.path.replace(/\/+$/, ''))) {
      href = browseUrl(r.path) + u.hash;
    } else if (r.mode === 'view') {
      props.onOpenFile?.();
    }
    navigate(href);
  };

  // Something to read: rendered Markdown, or loaded text.
  const ready = () => {
    const l = current();
    return !!l && (props.readme.format === 'markdown' ? renderedKey() === l.key : true);
  };

  const noteText = (p: Problem) =>
    p.kind === 'large' ? `${entry().name} is ${formatSize(p.size)}, too large to show here.` : `Couldn't load ${entry().name}`;

  return (
    <section class="readme" aria-label={entry().name} data-readme>
      <div class="readme-hd">
        <button
          class="ibtn"
          aria-label={readmeOpen() ? 'Collapse README' : 'Expand README'}
          aria-expanded={readmeOpen() ? 'true' : 'false'}
          data-action="readme-toggle"
          onClick={() => setReadmeOpen(!readmeOpen())}
        >
          <Icon name="chd" />
        </button>
        <KindIcon kind={entry().kind} />
        <a class="readme-nm" href={viewUrl(entry().path)}>
          {entry().name}
        </a>
        <span class="readme-sz">{formatSize(entry().size)}</span>
      </div>
      <div class="readme-bd" hidden={!readmeOpen()}>
        <Show when={issue()}>
          {(p) => (
            <p class="readme-note" data-readme-note={p().kind}>
              {noteText(p())} <a href={viewUrl(entry().path)}>Open</a>
            </p>
          )}
        </Show>
        <Show when={!issue() && !ready() && readmeOpen() && props.active}>
          <p class="readme-note" role="status">
            Loading…
          </p>
        </Show>
        <Show
          when={props.readme.format === 'markdown'}
          fallback={<pre class="readme-txt" ref={(el) => (plain = el)} hidden={!ready()} />}
        >
          <article
            class="md"
            ref={(el) => {
              // A new article is empty, whatever the last one held.
              article = el;
              setRenderedKey(null);
            }}
            hidden={!ready()}
            onClick={onClick}
            aria-label={entry().name}
          />
        </Show>
      </div>
    </section>
  );
}
