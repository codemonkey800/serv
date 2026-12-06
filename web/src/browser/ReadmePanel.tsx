import { Show } from '@solidjs/web';
import { createEffect, createSignal } from 'solid-js';
import { isAbort } from '../api/error';
import { navigate, rawUrl, viewUrl } from '../app/router';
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
export default function ReadmePanel(props: { readme: Readme; active: boolean }) {
  const [loaded, setLoaded] = createSignal<Loaded | null>(null, { ownedWrite: true });
  const [problem, setProblem] = createSignal<Problem | null>(null, { ownedWrite: true });
  let article: HTMLElement | undefined;
  let plain: HTMLElement | undefined;
  let art: Article | undefined;
  // The load key whose Markdown is in the article, so a theme change doesn't render it again.
  let renderedKey: string | null = null;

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
          setLoaded({ key, text });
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
  createEffect(
    () => ({ l: current(), theme: resolvedTheme(), md: props.readme.format === 'markdown' }),
    ({ l, theme, md }) => {
      if (!l || !md) return;
      let stale = false;
      import('../viewers/markdown/article').then(
        (a) => {
          if (stale || !article) return;
          art = a;
          if (renderedKey !== l.key) {
            renderedKey = l.key;
            article.replaceChildren(a.renderMarkdown(l.text, a.docBase(entry().path, rawUrl(entry().path))));
          }
          a.enhance(article, theme, () => stale);
        },
        () => {},
      );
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
    if (link.kind === 'hash') art.hashTarget(article, link.href)?.scrollIntoView?.({ block: 'start' });
    else navigate(link.href);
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
        <Show when={!issue() && !current() && readmeOpen() && props.active}>
          <p class="readme-note" role="status">
            Loading…
          </p>
        </Show>
        <Show
          when={props.readme.format === 'markdown'}
          fallback={<pre class="readme-txt" ref={(el) => (plain = el)} hidden={!current()} />}
        >
          <article class="md" ref={(el) => (article = el)} hidden={!current()} onClick={onClick} aria-label={entry().name} />
        </Show>
      </div>
    </section>
  );
}
