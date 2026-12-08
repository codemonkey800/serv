import { highlight } from '../../lib/highlight';
import { drawDiagrams } from './mermaid';
import { ID_PREFIX } from './render';
import './markdown.css';

export { ID_PREFIX, docBase, renderMarkdown } from './render';

/** The element a `#slug` points at. Content ids carry DOMPurify's prefix. */
export function hashTarget(root: HTMLElement, hash: string): HTMLElement | null {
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
 * Highlights every fence in `root` and draws its Mermaid diagrams. `stale` says when the caller
 * has moved on (new content or theme), so late results are dropped.
 */
export function enhance(root: HTMLElement, theme: 'light' | 'dark', stale: () => boolean): void {
  for (const pre of root.querySelectorAll<HTMLElement>('pre.fence[data-lang]')) {
    const code = pre.querySelector('code');
    if (!code) continue;
    const src = (code.textContent ?? '').replace(/\n$/, '');
    highlight(src, pre.dataset.lang ?? null, theme).then(
      (html) => {
        if (!stale() && code.isConnected) code.innerHTML = html;
      },
      () => {},
    );
  }
  drawDiagrams(root, theme, stale).catch(() => {});
}

export type ArticleLink = { kind: 'hash'; href: string } | { kind: 'internal'; href: string };

/**
 * Classifies a click inside rendered Markdown. Returns null for clicks to leave alone: not on a
 * link in `root`, modified, not the primary button, or already handled. It neither navigates nor
 * prevents the default; the caller decides.
 */
export function articleLink(e: MouseEvent, root: HTMLElement): ArticleLink | null {
  const a = (e.target as Element | null)?.closest?.('a');
  if (!a || !root.contains(a)) return null;
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return null;
  const href = a.getAttribute('href') ?? '';
  if (a.hasAttribute('data-hash')) return { kind: 'hash', href };
  if (a.hasAttribute('data-internal')) return { kind: 'internal', href };
  return null;
}
