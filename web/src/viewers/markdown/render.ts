import DOMPurify from 'dompurify';
import MarkdownIt from 'markdown-it';
import anchor from 'markdown-it-anchor';
import footnote from 'markdown-it-footnote';
import taskLists from 'markdown-it-task-lists';
import { encodePath, zipEntryUrl } from '../../api/client';
import { isServUrl, stripPrefix } from '../../app/prefix';
import { browseUrl, rawUrl, viewUrl } from '../../app/router';
import { langFor } from '../../lib/highlight';

/** DOMPurify prefixes every id and name with this, so document content can't clobber globals. */
export const ID_PREFIX = 'user-content-';

// The mockup's link icon, shown beside a heading on hover.
const LINK_ICON =
  '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path fill="none" stroke="currentColor" ' +
  'stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="m11 6l1.5-1.5a5 5 0 0 1 8.415 ' +
  '3.51A5 5 0 0 1 19.5 11.5L18 13m-5 5l-1.5 1.5a5 5 0 0 1-8.415-3.51A5 5 0 0 1 4.5 12.5L6 11m3 4l6-6"/></svg>';

/** GitHub's heading slug: lowercase, punctuation dropped, spaces to hyphens. */
export function slugify(s: string): string {
  return s
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, '')
    .replace(/ /g, '-');
}

/** The Shiki grammar id for a fence's info string, e.g. `ts` or `rust`. */
export function fenceLang(info: string): string | null {
  const l = info.trim().split(/\s+/)[0]?.toLowerCase() ?? '';
  if (!l) return null;
  if (l === 'shell' || l === 'console') return 'shellscript';
  return langFor(l) ?? langFor('x.' + l) ?? l;
}

type Parser = InstanceType<typeof MarkdownIt>;

function createParser(): Parser {
  const md = new MarkdownIt({ html: true, linkify: false, typographer: false });
  md.use(taskLists, { enabled: false });
  md.use(footnote);
  md.use(anchor, {
    slugify,
    tabIndex: false,
    permalink: anchor.permalink.linkInsideHeader({
      symbol: LINK_ICON,
      placement: 'before',
      class: 'anchor',
      ariaHidden: true,
      space: false,
    }),
  });
  // Keep Markdown table alignment without retaining inline styles from the document.
  for (const rule of ['th_open', 'td_open']) {
    md.renderer.rules[rule] = (tokens, idx, options, _env, renderer) => {
      const token = tokens[idx];
      const alignment = String(token.attrGet('style') ?? '').match(/^text-align:(left|center|right)$/)?.[1];
      if (alignment) {
        token.attrs!.splice(token.attrIndex('style'), 1);
        token.attrJoin('class', `md-align-${alignment}`);
      }
      return renderer.renderToken(tokens, idx, options);
    };
  }
  // Every block records the source line it starts on (1-based), so the viewer can tell the editor
  // which line is at the top. Inline tokens, closing tokens and raw HTML blocks have no element of their own.
  md.core.ruler.push('src_line', (state) => {
    for (const t of state.tokens) {
      if (t.map && t.nesting >= 0 && t.type !== 'inline' && t.type !== 'html_block') t.attrSet('data-src-line', String(t.map[0] + 1));
    }
    return true;
  });
  // Fences render as placeholders; the viewer highlights them, or draws Mermaid, after mount.
  md.renderer.rules.fence = (tokens, idx) => {
    const t = tokens[idx];
    const info = t.info ? md.utils.unescapeAll(t.info).trim() : '';
    const code = md.utils.escapeHtml(t.content);
    const at = t.map ? ` data-src-line="${t.map[0] + 1}"` : '';
    if (info.split(/\s+/)[0]?.toLowerCase() === 'mermaid') {
      return (
        `<div class="mmd" data-mermaid=""${at}><span class="tag">mermaid</span>` +
        `<pre class="mmd-src"><code>${code}</code></pre></div>\n`
      );
    }
    const lang = fenceLang(info);
    const attr = lang ? ` data-lang="${md.utils.escapeHtml(lang)}"` : '';
    return `<pre class="fence"${attr}${at}><code>${code}</code></pre>\n`;
  };
  return md;
}

let parser: Parser | undefined;

/** Markdown to HTML, unsanitized. */
export function toHtml(src: string): string {
  parser ??= createParser();
  return parser.render(src);
}

/** True when the source has a ```mermaid fence, so the viewer knows to import Mermaid. */
export function hasMermaid(src: string): boolean {
  return /^ {0,3}(`{3,}|~{3,})\s*mermaid\b/im.test(src);
}

/**
 * Drops script, iframe and the like, plus every event handler. Ids get `ID_PREFIX`.
 * DOMPurify's types allow a null fragment; that case yields an empty fragment, so it fails closed.
 */
export function sanitize(html: string): DocumentFragment {
  const frag = DOMPurify.sanitize(html, {
    RETURN_DOM_FRAGMENT: true,
    SANITIZE_NAMED_PROPS: true,
    FORBID_TAGS: ['script', 'iframe', 'frame', 'frameset', 'object', 'embed', 'base', 'meta', 'link', 'style', 'form'],
    FORBID_ATTR: ['style', 'popover', 'popovertarget', 'popovertargetaction', 'data-internal', 'data-external', 'data-hash'],
    ADD_ATTR: ['target'],
  });
  return frag ?? document.createDocumentFragment();
}

/** Where a document lives: its folder, and the archive holding it if it's a zip entry. */
export interface DocBase {
  /** Folder path, starting and ending with `/`. Inside an archive it's relative to the archive root. */
  dir: string;
  archive: string | null;
}

/** The base for a viewer's file: a zip entry's `src` names its archive. */
export function docBase(entryPath: string, src: string): DocBase {
  let archive: string | null = null;
  if (stripPrefix(src).startsWith('/__serv/zip/entry?')) archive = new URLSearchParams(src.slice(src.indexOf('?'))).get('path');
  const p = entryPath.startsWith('/') ? entryPath : '/' + entryPath;
  return { dir: p.slice(0, p.lastIndexOf('/') + 1), archive };
}

const SCHEME = /^[a-z][a-z0-9+.-]*:/i;

function decodeSegment(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** Resolves a relative reference against the folder. Returns null for absolute URLs and pure fragments. */
export function resolveRef(ref: string, base: DocBase): { path: string; search: string; hash: string } | null {
  const r = ref.trim();
  if (!r || r.startsWith('#') || r.startsWith('//') || SCHEME.test(r)) return null;
  let u: URL;
  try {
    u = new URL(r, 'http://doc' + encodePath(base.dir));
  } catch {
    return null;
  }
  return { path: u.pathname.split('/').map(decodeSegment).join('/'), search: u.search, hash: u.hash };
}

/** Raw bytes URL for a relative image or media `src`. */
export function rawRef(ref: string, base: DocBase): string | null {
  const r = resolveRef(ref, base);
  if (!r) return null;
  if (base.archive != null) return zipEntryUrl(base.archive, r.path.slice(1));
  return rawUrl(r.path) + r.search;
}

/** In-app URL for a relative link: a file's viewer, or a folder's browser when it ends in `/`. */
export function linkRef(ref: string, base: DocBase): string | null {
  const r = resolveRef(ref, base);
  if (!r) return null;
  if (base.archive != null) {
    const inner = r.path.slice(1);
    // Folders inside an archive open the archive's own listing.
    return inner && !inner.endsWith('/') ? viewUrl(base.archive, inner) + r.hash : viewUrl(base.archive);
  }
  // A link with its own query (`?download`, `?raw`) keeps it and goes to the server as written.
  if (r.search) return rawUrl(r.path) + r.search + r.hash;
  if (r.path.endsWith('/')) return browseUrl(r.path) + r.hash;
  return viewUrl(r.path) + r.hash;
}

function isExternal(href: string): boolean {
  return /^https?:\/\//i.test(href) || href.startsWith('//');
}

/** True when the browser would fetch `ref`, as written in the page, from a `/__serv/` route. */
export function isServMediaUrl(ref: string): boolean {
  let url: URL;
  try {
    url = new URL(ref, document.baseURI);
  } catch {
    return false;
  }
  return url.origin === location.origin && isServUrl(url.pathname.split('/').map(decodeSegment).join('/'));
}

function rewriteSrcset(value: string, base: DocBase): string {
  // Read the whole URL token, including internal commas. A trailing comma followed by whitespace
  // separates a bare URL, and a comma after a descriptor also separates candidates.
  const urlToken = /[\t\n\f\r ]*([^\t\n\f\r ]+)/y;
  const descriptorAndSeparator = /([\t\n\f\r ]+(?:0*[1-9]\d*w|(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?x))?[\t\n\f\r ]*(,|$)/y;
  const kept: string[] = [];
  while (true) {
    const token = urlToken.exec(value);
    if (!token) return '';
    const bareSeparator = token[1].endsWith(',');
    const ref = bareSeparator ? token[1].slice(0, -1) : token[1];
    if (!ref || ref.startsWith(',') || ref.endsWith(',')) return '';
    try {
      new URL(ref, document.baseURI);
    } catch {
      return '';
    }

    descriptorAndSeparator.lastIndex = urlToken.lastIndex;
    const tail = bareSeparator ? null : descriptorAndSeparator.exec(value);
    if (!bareSeparator && !tail) return '';

    const u = rawRef(ref, base);
    if (!(isServMediaUrl(ref) || (base.archive == null && u && isServMediaUrl(u)))) {
      // A rewritten query can end in a comma after rawRef drops its fragment.
      const url = u?.replace(/,$/, '%2C') ?? ref;
      kept.push(url + (tail?.[1] ?? ''));
    }

    if (!bareSeparator && !tail?.[2]) return kept.join(', ');
    if (tail) urlToken.lastIndex = descriptorAndSeparator.lastIndex;
  }
}

/** Rewrites links and media in the sanitized fragment for this document's folder. */
export function rewrite(frag: DocumentFragment, base: DocBase): void {
  for (const el of frag.querySelectorAll<HTMLElement>('img[src], video[src], audio[src], source[src], video[poster], img[srcset], source[srcset]')) {
    for (const attr of ['src', 'poster']) {
      const v = el.getAttribute(attr);
      if (v == null) continue;
      const u = rawRef(v, base);
      // Check both the source URL and the resolved file URL. Archive-relative files use a viewer-generated ZIP URL.
      if (isServMediaUrl(v) || (base.archive == null && u && isServMediaUrl(u))) {
        el.removeAttribute(attr);
        continue;
      }
      if (u) el.setAttribute(attr, u);
    }
    if (el.matches('img[srcset], source[srcset]')) {
      const srcset = rewriteSrcset(el.getAttribute('srcset')!, base);
      if (srcset) el.setAttribute('srcset', srcset);
      else el.removeAttribute('srcset');
    }
  }
  for (const a of frag.querySelectorAll<HTMLAnchorElement>('a[href]')) {
    const href = a.getAttribute('href') ?? '';
    if (href.startsWith('#')) {
      a.setAttribute('data-hash', '');
      continue;
    }
    if (isExternal(href)) {
      a.setAttribute('target', '_blank');
      a.setAttribute('rel', 'noopener noreferrer');
      a.setAttribute('data-external', '');
      continue;
    }
    if (SCHEME.test(href)) continue;
    const u = linkRef(href, base);
    if (u) {
      a.setAttribute('href', u);
      a.removeAttribute('target');
      // A link with its own query (`?download`, `?raw`) is a real request: the router and the
      // click handlers leave it to the browser instead of pushing it as a route. `?view` is a route.
      const q = base.archive == null ? (resolveRef(href, base)?.search ?? '') : '';
      if (q && !new URLSearchParams(q).has('view')) a.setAttribute('data-external', '');
      else a.setAttribute('data-internal', '');
    }
  }
}

/** Markdown source to a sanitized, rewritten fragment ready to insert. */
export function renderMarkdown(src: string, base: DocBase): DocumentFragment {
  const frag = sanitize(toHtml(src));
  rewrite(frag, base);
  return frag;
}
