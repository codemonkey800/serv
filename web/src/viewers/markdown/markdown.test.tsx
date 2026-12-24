import { fireEvent, render, screen } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { setPrefixForTest } from '../../app/prefix';
import { theme } from '../../app/theme';
import { clearPreloads } from '../../viewer/preload';
import type { EditProps, ViewerProps } from '../types';
import { press } from '../../browser/testutil';
import MarkdownViewer, { RAW_KEY, RAW_ONLY_BYTES } from '.';
import { articleLink, hashTarget } from './article';
import { docBase, fenceLang, hasMermaid, linkRef, rawRef, renderMarkdown, slugify } from './render';

const mm = vi.hoisted(() => ({
  imported: 0,
  init: [] as { theme?: string; securityLevel?: string }[],
  parses: 0,
  renders: [] as string[],
  fail: false,
  /** The plugin ids of each registerPlugins call. */
  registered: [] as string[][],
  failRegister: false,
  /** The packs of each registerIconPacks call. */
  packs: [] as { name: string; loader?: () => unknown; icons?: { icons: Record<string, unknown> } }[][],
  /** The source whose renders warn about an icon. */
  iconWarning: '',
}));
vi.mock('mermaid', () => {
  mm.imported++;
  return {
    default: {
      initialize: (cfg: { theme?: string; securityLevel?: string }) => mm.init.push(cfg),
      render: async (id: string, src: string) => {
        mm.renders.push(src);
        if (mm.fail) throw new Error('Parse error on line 1');
        const warnings = src === mm.iconWarning ? [{ code: 'ICON_NOT_RENDERED' }] : [];
        return { svg: `<svg id="${id}" data-theme-drawn="${mm.init.at(-1)?.theme}"><g/></svg>`, warnings };
      },
      parse: async () => {
        mm.parses++;
        return { diagramType: 'flowchart-v2', config: {}, warnings: [] };
      },
      registerPlugins: async (plugins: { id: string }[]) => {
        mm.registered.push(plugins.map((p) => p.id));
        if (mm.failRegister) {
          mm.failRegister = false;
          throw new Error('registration failed');
        }
      },
      registerIconPacks: (packs: (typeof mm.packs)[number]) => void mm.packs.push(packs),
    },
  };
});
vi.mock('@mermaid-js/plugin-math', () => ({ math: { id: 'math' } }));
vi.mock('@mermaid-js/plugin-hand-drawn', () => ({ handDrawn: { id: 'hand-drawn' } }));
vi.mock('@mermaid-js/plugin-icons', () => ({ icons: { id: 'icons' } }));
vi.mock('@mermaid-js/plugin-html-labels', () => ({ htmlLabels: { id: 'html-labels' } }));
vi.mock('@mermaid-js/layout-grid', () => ({ default: { id: 'grid' } }));
vi.mock('@mermaid-js/layout-elk', () => ({ default: { id: 'elk' } }));

function entry(name: string, size = 100, path = '/docs/' + name): Entry {
  return { name, path, kind: 'markdown', mime: 'text/markdown', size, mtime: 0, isDir: false, isSymlink: false, hidden: false };
}

function props(e: Entry, src = '/docs/' + encodeURIComponent(e.name), edit?: EditProps): ViewerProps {
  return { entry: e, src, siblings: [e], onEnded() {}, setActions() {}, edit };
}

function serve(body: string) {
  const f = vi.fn(async () => new Response(body));
  vi.stubGlobal('fetch', f);
  return f;
}

const settle = async () => {
  for (let i = 0; i < 8; i++) {
    await new Promise((r) => setTimeout(r, 0));
    flush();
  }
};

const base = { dir: '/docs/guide/', archive: null };
const html = (md: string, b = base) => {
  const div = document.createElement('div');
  div.append(renderMarkdown(md, b));
  return div;
};

beforeEach(() => {
  mm.init = [];
  mm.parses = 0;
  mm.renders = [];
  mm.fail = false;
  mm.registered = [];
  mm.failRegister = false;
  mm.packs = [];
  mm.iconWarning = '';
  localStorage.clear();
  history.replaceState(null, '', '/docs/notes.md?view');
  theme().setMode('light');
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  clearPreloads();
});

describe('rendering', () => {
  it('renders GFM tables and strikethrough', () => {
    const d = html('| a | b |\n|---|:-:|\n| 1 | 2 |\n\n~~gone~~');
    expect(d.querySelectorAll('table th')).toHaveLength(2);
    expect(d.querySelector('td:nth-child(2)')).toHaveClass('md-align-center');
    expect(d.querySelector('s, del')?.textContent).toBe('gone');
  });

  it('renders task lists with disabled checkboxes', () => {
    const d = html('- [x] done\n- [ ] todo');
    const boxes = d.querySelectorAll<HTMLInputElement>('li.task-list-item input[type=checkbox]');
    expect(boxes).toHaveLength(2);
    expect(boxes[0].checked).toBe(true);
    expect(boxes[1].checked).toBe(false);
    for (const b of boxes) expect(b.disabled).toBe(true);
  });

  it('renders footnotes with working back and forth links', () => {
    const d = html('Text[^1].\n\n[^1]: The note.');
    const ref = d.querySelector<HTMLAnchorElement>('sup.footnote-ref a');
    expect(ref).not.toBeNull();
    const id = ref!.getAttribute('href')!.slice(1);
    expect(d.querySelector(`#user-content-${id}`)?.textContent).toContain('The note.');
    expect(ref!.hasAttribute('data-hash')).toBe(true);
  });

  it('leaves linkify and typographer off', () => {
    const d = html('see example.com -- "quoted"');
    expect(d.querySelector('a')).toBeNull();
    expect(d.textContent).toContain('-- "quoted"');
  });

  it('gives headings GitHub slugs and a hover link', () => {
    expect(slugify('Hello, World!')).toBe('hello-world');
    expect(slugify('API: v2.0 (beta)')).toBe('api-v20-beta');
    expect(slugify('Ünïcode héading')).toBe('ünïcode-héading');
    const d = html('# Hello, World!\n\n## Images\n\n## Hello, World!');
    const [h1, h2, h3] = d.querySelectorAll('h1, h2');
    // DOMPurify prefixes ids, so a heading like "Images" can't clobber document.images.
    expect(h1.id).toBe('user-content-hello-world');
    expect(h2.id).toBe('user-content-images');
    expect(h3.id).toBe('user-content-hello-world-1');
    const a = h1.querySelector('a.anchor');
    expect(a?.getAttribute('href')).toBe('#hello-world');
    expect(a?.getAttribute('aria-hidden')).toBe('true');
    expect(a?.querySelector('svg')).not.toBeNull();
  });

  it('maps fence info strings to grammars', () => {
    expect(fenceLang('ts')).toBe('typescript');
    expect(fenceLang('rust {.numbered}')).toBe('rust');
    expect(fenceLang('sh')).toBe('shellscript');
    expect(fenceLang('dockerfile')).toBe('docker');
    expect(fenceLang('')).toBeNull();
    const d = html('```ts\nlet a = 1;\n```');
    expect(d.querySelector('pre.fence')?.getAttribute('data-lang')).toBe('typescript');
  });
});

describe('source lines', () => {
  const src = [
    '# Title', // 1
    '',
    'First paragraph.', // 3
    '',
    '- one', // 5
    '- two', // 6
    '',
    '```ts', // 8
    'const a = 1;',
    '```',
    '',
    '```mermaid', // 12
    'graph TD; A-->B',
    '```',
    '',
    '| a | b |', // 16
    '|---|---|',
    '| 1 | 2 |', // 18
    '',
    '> quote', // 20
  ].join('\n');
  const lineOf = (d: HTMLElement, sel: string) => d.querySelector(sel)?.getAttribute('data-src-line');

  it('marks each block with the line it starts on, and keeps the mark through sanitize', () => {
    const d = html(src);
    expect(lineOf(d, 'h1')).toBe('1');
    expect(lineOf(d, 'p')).toBe('3');
    expect(lineOf(d, 'ul')).toBe('5');
    expect([...d.querySelectorAll('li')].map((li) => li.getAttribute('data-src-line'))).toEqual(['5', '6']);
    expect(lineOf(d, 'pre.fence')).toBe('8');
    expect(lineOf(d, '.mmd')).toBe('12');
    expect(lineOf(d, 'table')).toBe('16');
    expect([...d.querySelectorAll('tr')].map((tr) => tr.getAttribute('data-src-line'))).toEqual(['16', '18']);
    expect(lineOf(d, 'blockquote')).toBe('20');
  });

  it('leaves raw HTML blocks as the author wrote them', () => {
    const d = html('<div id="x">hi</div>\n\ntext');
    expect(d.querySelector('div')?.hasAttribute('data-src-line')).toBe(false);
    expect(lineOf(d, 'p')).toBe('3');
  });
});

describe('sanitizing', () => {
  it('drops popover attributes', () => {
    const d = html('<div popover>Details</div><button popovertarget="details" popovertargetaction="show">Open</button>');
    expect(d.querySelector('div')?.textContent).toBe('Details');
    expect(d.querySelector('button')?.textContent).toBe('Open');
    expect(d.querySelector('[popover], [popovertarget], [popovertargetaction]')).toBeNull();
  });

  it('drops inline styles from raw HTML', () => {
    const d = html('<div style="color: red">Text</div>');
    expect(d.querySelector('div')?.textContent).toBe('Text');
    expect(d.querySelector('[style]')).toBeNull();
  });

  it('drops scripts, iframes and event handlers but keeps raw HTML', () => {
    const d = html(
      '<div class="note"><b>ok</b></div>\n\n<script>window.pwned = 1</script>\n\n' +
        '<img src="x.png" onerror="window.pwned = 1">\n\n<iframe src="https://evil.test"></iframe>\n\n' +
        '<a href="javascript:alert(1)" onclick="x()">bad</a>',
    );
    expect(d.querySelector('div.note b')?.textContent).toBe('ok');
    expect(d.querySelector('script')).toBeNull();
    expect(d.querySelector('iframe')).toBeNull();
    const img = d.querySelector('img')!;
    expect(img.hasAttribute('onerror')).toBe(false);
    const a = d.querySelector('a')!;
    expect(a.hasAttribute('onclick')).toBe(false);
    expect(a.getAttribute('href') ?? '').not.toMatch(/javascript/i);
    expect(d.innerHTML).not.toMatch(/onerror|onclick|<script/i);
  });
});

describe('links and images', () => {
  it('derives link markers from the href instead of trusting source attributes', () => {
    const d = html(
      '<a href="https://example.com" data-internal data-hash>External</a> ' +
        '<a href="#section" data-external>Section</a>',
    );
    const [external, section] = d.querySelectorAll('a');
    expect(external).toHaveAttribute('data-external');
    expect(external).not.toHaveAttribute('data-internal');
    expect(external).not.toHaveAttribute('data-hash');
    expect(section).toHaveAttribute('data-hash');
    expect(section).not.toHaveAttribute('data-external');
  });

  it('rewrites relative image srcs to raw URLs in the file folder', () => {
    const d = html('![a](img/a.png) ![b](../shared/b%20c.png) ![c](my pic.png "t") ![d](<my pic.png>) ![e](/abs/e.png) ![f](https://x.test/f.png)');
    const srcs = [...d.querySelectorAll('img')].map((i) => i.getAttribute('src'));
    expect(srcs).toContain('/docs/guide/img/a.png');
    expect(srcs).toContain('/docs/shared/b%20c.png');
    expect(srcs).toContain('/docs/guide/my%20pic.png');
    expect(srcs).toContain('/abs/e.png');
    expect(srcs).toContain('https://x.test/f.png');
  });

  it('resolves references with ../, spaces and special characters', () => {
    expect(rawRef('../../up.png', base)).toBe('/up.png');
    expect(rawRef('../../../../past-root.png', base)).toBe('/past-root.png');
    expect(rawRef('a b/c#d.png', base)).toBe('/docs/guide/a%20b/c');
    expect(rawRef('a%23b.png', base)).toBe('/docs/guide/a%23b.png');
    expect(linkRef('other file.md', base)).toBe('/docs/guide/other%20file.md?view');
    expect(linkRef('../README.md#install', base)).toBe('/docs/README.md?view#install');
    expect(linkRef('../', base)).toBe('/docs/');
    expect(linkRef('sub dir/', base)).toBe('/docs/guide/sub%20dir/');
    expect(linkRef('file.txt?download', base)).toBe('/docs/guide/file.txt?download');
    expect(linkRef('#top', base)).toBeNull();
    expect(linkRef('mailto:a@b.c', base)).toBeNull();
  });

  it('routes files to ?view, folders to the browser, and opens external links in a new tab', () => {
    const d = html('[f](<../a b.md>) [g](sub/) [h](https://example.com) [i](#sec) [j](mailto:x@y.z)');
    const as = [...d.querySelectorAll('a')];
    const by = (t: string) => as.find((a) => a.textContent === t)!;
    expect(by('f').getAttribute('href')).toBe('/docs/a%20b.md?view');
    expect(by('f').hasAttribute('data-internal')).toBe(true);
    expect(by('g').getAttribute('href')).toBe('/docs/guide/sub/');
    expect(by('h').getAttribute('target')).toBe('_blank');
    expect(by('h').getAttribute('rel')).toContain('noopener');
    expect(by('i').getAttribute('href')).toBe('#sec');
    expect(by('i').hasAttribute('target')).toBe(false);
    expect(by('j').getAttribute('href')).toBe('mailto:x@y.z');
  });

  it('leaves query links to the browser and keeps ?view links as routes', () => {
    const d = html('[a](f.zip?download) [b](f.png?raw) [c](g.md?view) [d](g.md)');
    const by = (t: string) => [...d.querySelectorAll('a')].find((a) => a.textContent === t)!;
    expect(by('a').getAttribute('href')).toBe('/docs/guide/f.zip?download');
    expect(by('a').hasAttribute('data-external')).toBe(true);
    expect(by('a').hasAttribute('data-internal')).toBe(false);
    expect(by('a').hasAttribute('target')).toBe(false);
    expect(by('b').hasAttribute('data-external')).toBe(true);
    for (const t of ['c', 'd']) {
      expect(by(t).hasAttribute('data-internal')).toBe(true);
      expect(by(t).hasAttribute('data-external')).toBe(false);
    }
  });

  it('drops image and media sources that point at /__serv/ routes', () => {
    const d = html(
      [
        '![a](/__serv/download?path=/big)',
        '![b](/__serv/api/size?path=/)',
        '![c](../../__serv/x.png)',
        '![d](/%5F_serv/download)',
        '<video src="/__serv/download?path=/v" poster="/__serv/thumb?path=/v"></video>',
        '![ok](img/a.png)',
      ].join('\n\n'),
    );
    const imgs = [...d.querySelectorAll('img')];
    expect(imgs.map((i) => i.getAttribute('src'))).toEqual([null, null, null, null, '/docs/guide/img/a.png']);
    const v = d.querySelector('video')!;
    expect(v.hasAttribute('src')).toBe(false);
    expect(v.hasAttribute('poster')).toBe(false);
  });

  it('drops absolute same-origin media URLs for /__serv/ routes', () => {
    const d = html(
      `<img src="${location.origin}/__serv/download">\n\n` +
        `<video poster="//${location.host}/__serv/thumb"></video>\n\n` +
        '<img src="https://example.com/__serv/download">',
    );
    expect([...d.querySelectorAll('img')].map((img) => img.getAttribute('src'))).toEqual([
      null,
      'https://example.com/__serv/download',
    ]);
    expect(d.querySelector('video')).not.toHaveAttribute('poster');
  });

  it('drops relative /__serv/ srcset candidates and keeps safe URLs containing commas', () => {
    const d = html('<img srcset="https://example.com/a,b.png, /__serv/example 2x, https://example.com/c.png 3x">');
    expect(d.querySelector('img')).toHaveAttribute('srcset', 'https://example.com/a,b.png, https://example.com/c.png 3x');
  });

  it('drops absolute same-origin /__serv/ srcset candidates', () => {
    const d = html(`<img srcset="${location.origin}/__serv/example 1x,https://example.com/__serv/example 2x">`);
    expect(d.querySelector('img')).toHaveAttribute('srcset', 'https://example.com/__serv/example 2x');
  });

  it('removes srcset when no candidates remain', () => {
    const d = html('<img srcset="/__serv/example 1x, ../../__serv/other 2x">');
    expect(d.querySelector('img')).not.toHaveAttribute('srcset');
  });

  it('removes malformed srcset instead of keeping a partial list', () => {
    const d = html('<img srcset="img/a.png 1x, img/b.png unknown">');
    expect(d.querySelector('img')).not.toHaveAttribute('srcset');
  });

  it('rewrites relative srcset URLs and keeps their density descriptors', () => {
    const d = html('<img srcset="img/a.png 2x">');
    expect(d.querySelector('img')).toHaveAttribute('srcset', '/docs/guide/img/a.png 2x');
  });

  it('guards and rewrites srcset on picture sources', () => {
    const d = html('<picture><source srcset="/__serv/example 100w, img/a.png 200w"><img src="img/b.png"></picture>');
    expect(d.querySelector('picture source')).toHaveAttribute('srcset', '/docs/guide/img/a.png 200w');
  });

  it('rewrites relative srcset URLs inside an archive to ZIP entry URLs', () => {
    const b = docBase('docs/readme.md', '/__serv/zip/entry?path=/a%20b.zip&entry=docs%2Freadme.md');
    const d = renderMarkdown('<img srcset="img/a.png 2x">', b);
    expect(d.querySelector('img')?.getAttribute('srcset')).toBe('/__serv/zip/entry?path=/a%20b.zip&entry=docs%2Fimg%2Fa.png 2x');
  });

  it('resolves images and links inside an archive against the archive', () => {
    const b = docBase('docs/readme.md', '/__serv/zip/entry?path=/a%20b.zip&entry=docs%2Freadme.md');
    expect(b).toEqual({ dir: '/docs/', archive: '/a b.zip' });
    expect(rawRef('img/x.png', b)).toBe('/__serv/zip/entry?path=/a%20b.zip&entry=docs%2Fimg%2Fx.png');
    expect(linkRef('../other.md', b)).toBe('/a%20b.zip?view&entry=other.md');
  });

  it('navigates in-app on a relative link click', async () => {
    serve('[next](next.md)\n\n## Section\n\n[jump](#section)');
    const push = vi.spyOn(history, 'pushState');
    const { container } = render(() => <MarkdownViewer {...props(entry('notes.md'))} />);
    await settle();
    const scroll = vi.fn();
    const h2 = container.querySelector('h2')!;
    h2.scrollIntoView = scroll;
    fireEvent.click(screen.getByText('jump'));
    expect(scroll).toHaveBeenCalled();
    expect(location.hash).toBe('#section');
    fireEvent.click(screen.getByText('next'));
    expect(location.pathname + location.search).toBe('/docs/next.md?view');
    expect(push).toHaveBeenCalled();
  });
});

describe('links and images under a path prefix', () => {
  beforeEach(() => setPrefixForTest('/files'));
  afterEach(() => setPrefixForTest(null));

  it('drops same-origin media URLs under the mounted /__serv/ path', () => {
    const d = html(
      `<img src="${location.origin}/files/__serv/download">\n\n` +
        '<img src="/files/__serv/thumb">',
    );
    expect([...d.querySelectorAll('img')].map((img) => img.getAttribute('src'))).toEqual([null, null]);
  });

  it('resolves refs to the right root-relative target, then prefixes them', () => {
    expect(rawRef('./i.png', base)).toBe('/files/docs/guide/i.png');
    expect(rawRef('../shared/b c.png', base)).toBe('/files/docs/shared/b%20c.png');
    expect(linkRef('../x.md', base)).toBe('/files/docs/x.md?view');
    expect(linkRef('sub/', base)).toBe('/files/docs/guide/sub/');
    expect(linkRef('file.txt?download', base)).toBe('/files/docs/guide/file.txt?download');
  });

  it('finds the archive of a prefixed zip-entry src', () => {
    const b = docBase('docs/readme.md', '/files/__serv/zip/entry?path=/a%20b.zip&entry=docs%2Freadme.md');
    expect(b).toEqual({ dir: '/docs/', archive: '/a b.zip' });
    expect(rawRef('img/x.png', b)).toBe('/files/__serv/zip/entry?path=/a%20b.zip&entry=docs%2Fimg%2Fx.png');
    expect(linkRef('../other.md', b)).toBe('/files/a%20b.zip?view&entry=other.md');
  });
});

describe('viewer', () => {
  it('renders the document with highlighted code fences', async () => {
    serve('# Title\n\n```rust\nfn main() {}\n```\n');
    const { container } = render(() => <MarkdownViewer {...props(entry('notes.md'))} />);
    await settle();
    expect(container.querySelector('article.md h1')?.textContent).toContain('Title');
    await vi.waitFor(() => expect(container.querySelector('pre.fence code span[style]')).not.toBeNull());
    expect(container.querySelector('pre.fence code')?.textContent).toBe('fn main() {}');
    expect(container.querySelector('.meta')?.textContent).toContain('5 lines');
  });

  it('scrolls to the heading named in the URL hash', async () => {
    history.replaceState(null, '', '/docs/notes.md?view#second');
    const scroll = vi.fn();
    const orig = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) {
      scroll(this.id);
    };
    try {
      serve('# First\n\n# Second\n');
      render(() => <MarkdownViewer {...props(entry('notes.md'))} />);
      await settle();
      expect(scroll).toHaveBeenCalledWith('user-content-second');
    } finally {
      HTMLElement.prototype.scrollIntoView = orig;
    }
  });
});

describe('mermaid', () => {
  it('detects mermaid fences', () => {
    expect(hasMermaid('```mermaid\ngraph TD\n```')).toBe(true);
    expect(hasMermaid('~~~ mermaid\n~~~')).toBe(true);
    expect(hasMermaid('```js\nmermaid\n```')).toBe(false);
  });

  it('does not import mermaid without a mermaid fence', async () => {
    const before = mm.imported;
    serve('# No diagrams\n\n```js\nlet a\n```');
    const { container } = render(() => <MarkdownViewer {...props(entry('plain.md'))} />);
    await settle();
    expect(container.querySelector('article h1')).not.toBeNull();
    expect(mm.imported).toBe(before);
    expect(mm.renders).toEqual([]);
  });

  it('imports mermaid for a mermaid fence, strict, and redraws on theme change', async () => {
    serve('# D\n\n```mermaid\ngraph TD; A-->B\n```');
    const { container } = render(() => <MarkdownViewer {...props(entry('d.md'))} />);
    await vi.waitFor(() => expect(container.querySelector('.mmd-out svg')).not.toBeNull());
    expect(mm.imported).toBe(1);
    expect(mm.renders).toEqual(['graph TD; A-->B']);
    expect(mm.init.at(-1)).toMatchObject({
      securityLevel: 'strict',
      theme: 'classic',
      fontFamily: '"trebuchet ms", verdana, arial, sans-serif',
      imageLabels: true,
    });
    expect(container.querySelector('.mmd')?.classList.contains('ok')).toBe(true);

    theme().setMode('dark');
    flush();
    await vi.waitFor(() =>
      expect(container.querySelector('.mmd-out svg')?.getAttribute('data-theme-drawn')).toBe('classic-dark'),
    );
    expect(mm.init.at(-1)).toMatchObject({ securityLevel: 'strict', theme: 'classic-dark' });
    expect(mm.renders).toHaveLength(2);
  });

  it('shows a failed diagram error under its source', async () => {
    mm.fail = true;
    serve('```mermaid\nnot a diagram\n```');
    const { container } = render(() => <MarkdownViewer {...props(entry('bad.md'))} />);
    await vi.waitFor(() => expect(container.querySelector('.mmd-err')).not.toBeNull());
    const block = container.querySelector('.mmd')!;
    expect(block.classList.contains('ok')).toBe(false);
    expect(block.querySelector('.mmd-src')?.textContent).toContain('not a diagram');
    expect(block.querySelector('.mmd-err')?.textContent).toContain('Parse error on line 1');
    // The error follows the source.
    expect(block.querySelector('.mmd-src ~ .mmd-err')).not.toBeNull();
  });
});

describe('raw toggle', () => {
  it('switches to highlighted source and persists the choice', async () => {
    serve('# Title\n\nbody\n');
    const first = render(() => <MarkdownViewer {...props(entry('notes.md'))} />);
    await settle();
    const rawBtn = first.container.querySelector<HTMLButtonElement>('[data-action=raw]')!;
    expect(rawBtn.getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(rawBtn);
    flush();
    await settle();
    expect(rawBtn.getAttribute('aria-pressed')).toBe('true');
    expect(localStorage.getItem(RAW_KEY)).toBe('1');
    expect(first.container.querySelector<HTMLElement>('article.md')!.hidden).toBe(true);
    await vi.waitFor(() => expect(first.container.querySelector('pre.mdraw span[style]')).not.toBeNull());
    expect(first.container.querySelector('pre.mdraw')?.textContent).toBe('# Title\n\nbody\n');
    first.unmount();

    // A new viewer opens raw.
    const second = render(() => <MarkdownViewer {...props(entry('notes.md'))} />);
    await settle();
    expect(second.container.querySelector('pre.mdraw')).not.toBeNull();
    fireEvent.click(second.container.querySelector('[data-action=rendered]')!);
    flush();
    await settle();
    expect(localStorage.getItem(RAW_KEY)).toBe('0');
    expect(second.container.querySelector('pre.mdraw')).toBeNull();
    expect(second.container.querySelector('article.md h1')?.textContent).toContain('Title');
  });

  it('opens files over 5 MB raw with a notice', async () => {
    serve('# Huge\n');
    const { container } = render(() => <MarkdownViewer {...props(entry('big.md', RAW_ONLY_BYTES + 1))} />);
    await settle();
    expect(container.querySelector('[data-big]')?.textContent).toContain('opens as raw source');
    expect(container.querySelector('pre.mdraw')?.textContent).toContain('# Huge');
    const rendered = container.querySelector<HTMLButtonElement>('[data-action=rendered]')!;
    expect(rendered.disabled).toBe(true);
    fireEvent.click(rendered);
    flush();
    expect(container.querySelector('pre.mdraw')).not.toBeNull();
    expect(container.querySelector('article.md h1')).toBeNull();
  });

  it('shows the fallback when the file fails to load', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('nope', { status: 500 })));
    const { container } = render(() => <MarkdownViewer {...props(entry('gone.md'))} />);
    await settle();
    expect(container.querySelector('[data-viewer=fallback]')).not.toBeNull();
  });
});

describe('article helpers', () => {
  const article = (md: string) => {
    const root = document.createElement('article');
    root.append(renderMarkdown(md, base));
    document.body.append(root);
    return root;
  };
  const click = (el: Element, init: MouseEventInit = {}) => {
    let ev!: MouseEvent;
    el.addEventListener('click', (e) => (ev = e as MouseEvent), { once: true });
    el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ...init }));
    return ev;
  };

  afterEach(() => {
    document.body.replaceChildren();
  });

  describe('hashTarget', () => {
    it('finds a heading by its slug, through the id prefix', () => {
      const root = article('# First\n\n# Second\n');
      expect(hashTarget(root, '#second')?.id).toBe('user-content-second');
      expect(hashTarget(root, 'first')?.id).toBe('user-content-first');
    });

    it('matches a plain id', () => {
      const root = document.createElement('div');
      root.innerHTML = '<p id="plain">x</p>';
      expect(hashTarget(root, '#plain')?.id).toBe('plain');
    });

    it('decodes a percent-encoded hash', () => {
      const root = article('# Café au lait\n');
      expect(hashTarget(root, '#caf%C3%A9-au-lait')?.textContent).toBe('Café au lait');
    });

    it('returns null for an empty, unknown or malformed hash', () => {
      const root = article('# First\n');
      expect(hashTarget(root, '')).toBeNull();
      expect(hashTarget(root, '#')).toBeNull();
      expect(hashTarget(root, '#missing')).toBeNull();
      expect(hashTarget(root, '#%E0%A4%A')).toBeNull();
    });
  });

  describe('articleLink', () => {
    const link = (md: string, text: string, init?: MouseEventInit) => {
      const root = article(md);
      const a = [...root.querySelectorAll('a')].find((x) => x.textContent === text)!;
      return { root, result: articleLink(click(a, init), root) };
    };

    it('classifies a #fragment link as hash', () => {
      expect(link('[jump](#section)', 'jump').result).toEqual({ kind: 'hash', href: '#section' });
    });

    it('classifies a relative link as internal', () => {
      expect(link('[next](next.md)', 'next').result).toEqual({ kind: 'internal', href: '/docs/guide/next.md?view' });
    });

    it('ignores a query link, which the browser follows', () => {
      expect(link('[dl](f.zip?download)', 'dl').result).toBeNull();
    });

    it('ignores an external link', () => {
      expect(link('[out](https://example.com/)', 'out').result).toBeNull();
    });

    it('ignores modified and non-primary clicks', () => {
      for (const init of [{ ctrlKey: true }, { metaKey: true }, { shiftKey: true }, { altKey: true }, { button: 1 }]) {
        expect(link('[next](next.md)', 'next', init).result).toBeNull();
      }
    });

    it('ignores a click that was already prevented', () => {
      const root = article('[next](next.md)');
      const a = root.querySelector('a')!;
      a.addEventListener('click', (e) => e.preventDefault());
      expect(articleLink(click(a), root)).toBeNull();
    });

    it('ignores clicks off a link, and links outside the root', () => {
      const root = article('text [next](next.md)');
      expect(articleLink(click(root.querySelector('p')!), root)).toBeNull();
      const other = document.createElement('a');
      other.setAttribute('data-internal', '');
      other.href = '/x';
      document.body.append(other);
      expect(articleLink(click(other), root)).toBeNull();
    });

    it('finds the link from an element inside it', () => {
      const root = article('[**bold** jump](#section)');
      const strong = root.querySelector('a strong')!;
      expect(articleLink(click(strong), root)).toEqual({ kind: 'hash', href: '#section' });
    });
  });
});

describe('edit mode', () => {
  function disk(body: string) {
    const state = { body, gets: 0, puts: [] as string[] };
    vi.stubGlobal(
      'fetch',
      vi.fn(async (_url: string, init?: RequestInit) => {
        if (init?.method === 'PUT') {
          state.body = String(init.body);
          state.puts.push(state.body);
          const e = { ...entry('notes.md', state.body.length), mtime: 5 };
          return new Response(JSON.stringify(e), { headers: { ETag: '"v2"', 'Content-Type': 'application/json' } });
        }
        state.gets++;
        return new Response(state.body, { headers: { ETag: '"v1"' } });
      }),
    );
    return state;
  }
  const editProps = (over: Partial<EditProps> = {}): EditProps => ({
    maxBytes: 1024,
    onSaved: vi.fn(),
    setDirty: vi.fn(),
    ...over,
  });

  it('has no Edit button without edit props', async () => {
    serve('# T\n');
    render(() => <MarkdownViewer {...props(entry('notes.md'))} />);
    await settle();
    expect(document.querySelector('[data-action="edit"]')).toBeNull();
  });

  it('disables Edit over the cap, with the reason', async () => {
    serve('# T\n');
    render(() => <MarkdownViewer {...props(entry('notes.md', 5000), undefined, editProps())} />);
    await settle();
    const b = document.querySelector('[data-action="edit"]') as HTMLButtonElement;
    expect(b.disabled).toBe(true);
    expect(b.title).toMatch(/read-only/);
    press('e');
    await settle();
    expect(document.querySelector('[data-editor]')).toBeNull();
  });

  it('edits on the button and the E key, wraps the field, and shows the new rendering after a save', async () => {
    const d = disk('# Old\n');
    const [e, setE] = createSignal(entry('notes.md', 6));
    const setDirty = vi.fn();
    const onSaved = vi.fn((saved: Entry) => setE(saved));
    const { container } = render(() => <MarkdownViewer {...props(e(), undefined, editProps({ setDirty, onSaved }))} />);
    await settle();
    expect(container.querySelector('article.md h1')?.textContent).toBe('Old');
    fireEvent.click(document.querySelector('[data-action="edit"]')!);
    const field = (await vi.waitFor(() => screen.getByLabelText('Edit notes.md'))) as HTMLTextAreaElement;
    expect(field.getAttribute('wrap')).toBe('soft');
    expect(container.querySelector('.mdv')).toHaveAttribute('hidden');
    await settle();
    fireEvent.input(field, { target: { value: '# Fresh\n' } });
    await settle();
    expect(setDirty).toHaveBeenLastCalledWith(true);
    fireEvent.click(document.querySelector('[data-action="save"]')!);
    await settle();
    expect(d.puts).toEqual(['# Fresh\n']);
    expect(setDirty).toHaveBeenLastCalledWith(false);
    const gets = d.gets;
    fireEvent.click(document.querySelector('[data-action="done"]')!);
    await settle();
    expect(document.querySelector('[data-editor]')).toBeNull();
    expect(container.querySelector('.mdv')).not.toHaveAttribute('hidden');
    expect(container.querySelector('article.md h1')?.textContent).toBe('Fresh');
    expect(d.gets).toBe(gets);
  });

  it('opens on E', async () => {
    disk('# T\n');
    render(() => <MarkdownViewer {...props(entry('notes.md'), undefined, editProps())} />);
    await settle();
    press('e');
    await vi.waitFor(() => expect(screen.getByLabelText('Edit notes.md')).toBeInTheDocument());
  });

  describe('opens where the viewer was', () => {
    const doc = ['# One', '', 'alpha', '', '## Two', '', 'beta', '', '## Three', '', 'gamma', ''].join('\n');
    const lineStart = (n: number) => doc.split('\n').slice(0, n - 1).reduce((a, l) => a + l.length + 1, 0);
    const rect = (top: number, height: number) => ({ top, height, width: 600, bottom: top + height, left: 0, right: 600, x: 0, y: top }) as DOMRect;
    const scrollTo = (el: HTMLElement, top: number) => Object.defineProperty(el, 'scrollTop', { value: top, configurable: true });

    async function open(raw: boolean, scrolled: number) {
      localStorage.setItem(RAW_KEY, raw ? '1' : '0');
      disk(doc);
      const { container } = render(() => <MarkdownViewer {...props(entry('notes.md', doc.length), undefined, editProps({ maxBytes: 1 << 20 }))} />);
      await settle();
      const scroller = container.querySelector('.mdmain') as HTMLElement;
      scrollTo(scroller, scrolled);
      vi.spyOn(scroller, 'getBoundingClientRect').mockReturnValue(rect(0, 400));
      vi.spyOn(container.querySelector('article')!, 'getBoundingClientRect').mockReturnValue(rect(-scrolled, 1200));
      return { container, scroller };
    }
    const edit = async () => {
      fireEvent.click(document.querySelector('[data-action="edit"]')!);
      const field = (await vi.waitFor(() => screen.getByLabelText('Edit notes.md'))) as HTMLTextAreaElement;
      await settle();
      return field;
    };

    it('rendered: the block crossing the top edge, at the start of its line', async () => {
      const { container } = await open(false, 300);
      // Blocks stacked 100px apart; scrolled 300px puts the "## Two" heading (line 5) at -50..50.
      const tops = new Map([['1', -300], ['3', -250], ['5', -50], ['7', 50], ['9', 150], ['11', 250]]);
      for (const el of container.querySelectorAll<HTMLElement>('[data-src-line]')) {
        vi.spyOn(el, 'getBoundingClientRect').mockReturnValue(rect(tops.get(el.dataset.srcLine!) ?? 0, 100));
      }
      const field = await edit();
      expect(field.selectionStart).toBe(lineStart(5));
      expect(field.selectionEnd).toBe(lineStart(5));
    });

    it('rendered: the next block when the edge falls in a gap', async () => {
      const { container } = await open(false, 300);
      const tops = new Map([['1', -400], ['3', -300], ['5', 20], ['7', 120], ['9', 220], ['11', 320]]);
      for (const el of container.querySelectorAll<HTMLElement>('[data-src-line]')) {
        vi.spyOn(el, 'getBoundingClientRect').mockReturnValue(rect(tops.get(el.dataset.srcLine!) ?? 0, 60));
      }
      const field = await edit();
      expect(field.selectionStart).toBe(lineStart(5));
    });

    it('rendered: line 1 when not scrolled, without measuring', async () => {
      const { container } = await open(false, 0);
      const spy = vi.spyOn(container.querySelector('h1')!, 'getBoundingClientRect');
      const field = await edit();
      expect(field.selectionStart).toBe(0);
      expect(spy).not.toHaveBeenCalled();
    });

    describe('raw', () => {
      const nodeAtLine = (container: HTMLElement, n: number) => {
        // A position in the n-th line of the <pre>'s text.
        const pre = container.querySelector('.mdraw')!;
        const walker = document.createTreeWalker(pre, NodeFilter.SHOW_TEXT);
        let want = lineStart(n);
        for (let t = walker.nextNode(); t; t = walker.nextNode()) {
          const len = t.textContent!.length;
          if (want <= len) return { offsetNode: t, offset: want };
          want -= len;
        }
        throw new Error('no such line');
      };
      const stubPre = (container: HTMLElement) => vi.spyOn(container.querySelector('.mdraw')!, 'getBoundingClientRect').mockReturnValue(rect(-200, 600));
      afterEach(() => {
        Reflect.deleteProperty(document, 'caretPositionFromPoint');
        Reflect.deleteProperty(document, 'caretRangeFromPoint');
      });

      it('asks the browser for the text position at the top and counts the lines before it', async () => {
        const { container } = await open(true, 200);
        stubPre(container);
        const at = vi.fn(() => nodeAtLine(container, 7));
        Object.defineProperty(document, 'caretPositionFromPoint', { value: at, configurable: true });
        const field = await edit();
        expect(at).toHaveBeenCalledOnce();
        expect(field.selectionStart).toBe(lineStart(7));
      });

      it('falls back to caretRangeFromPoint', async () => {
        const { container } = await open(true, 200);
        stubPre(container);
        const p = nodeAtLine(container, 5);
        const range = document.createRange();
        range.setStart(p.offsetNode, p.offset);
        Object.defineProperty(document, 'caretRangeFromPoint', { value: () => range, configurable: true });
        const field = await edit();
        expect(field.selectionStart).toBe(lineStart(5));
      });

      it('opens at line 1 when the browser has neither call, or the point is outside the source', async () => {
        const { container } = await open(true, 200);
        stubPre(container);
        let field = await edit();
        expect(field.selectionStart).toBe(0);
        fireEvent.click(document.querySelector('[data-action="done"]')!);
        await settle();
        Object.defineProperty(document, 'caretPositionFromPoint', { value: () => ({ offsetNode: document.body, offset: 0 }), configurable: true });
        field = await edit();
        expect(field.selectionStart).toBe(0);
      });
    });
  });
});

// Keep this last: resetModules also reloads what later tests would import, Solid included.
describe('loading mermaid', () => {
  // A fresh copy of the module has nothing loaded yet, whatever ran before.
  const fresh = () => {
    vi.resetModules();
    return import('./mermaid');
  };
  const doc = (...sources: string[]) => {
    const root = document.createElement('div');
    root.innerHTML = sources.map((s) => `<div data-mermaid><pre class="mmd-src">${s}</pre></div>`).join('');
    return root;
  };
  const live = () => false;

  it('registers the plugins once', async () => {
    const { drawDiagrams, loadMermaid } = await fresh();
    await Promise.all([loadMermaid(), loadMermaid()]);
    const first = doc('one', 'two');
    await drawDiagrams(first, 'light', live);
    await drawDiagrams(doc('three'), 'light', live);
    await drawDiagrams(first, 'dark', live);
    expect(mm.renders).toHaveLength(5);
    expect(mm.registered).toEqual([['math', 'hand-drawn', 'icons', 'html-labels', 'grid', 'elk']]);
    expect(mm.packs).toHaveLength(1);
  });

  it('registers the Font Awesome pack under fa and fas, behind a loader', async () => {
    const { loadMermaid } = await fresh();
    await loadMermaid();
    expect(mm.packs.map((call) => call.map((p) => p.name))).toEqual([['fa', 'fas']]);
    for (const p of mm.packs[0]) expect(p.loader).toBeTypeOf('function');
  });

  it('blanks icons no pack has and renders once more, without looping', async () => {
    const { drawDiagrams } = await fresh();
    const src = 'A[fa:fa-user fa:fa-home fa:fa-nope fab:fa-github]';
    mm.iconWarning = src;
    const root = doc(src);
    await drawDiagrams(root, 'light', live);
    // The mock still warns on the second render, which is not followed by a third.
    expect(mm.renders).toEqual([src, src]);
    expect(root.querySelector('.mmd-out svg')).not.toBeNull();
    const [, blanked, restored] = mm.packs;
    expect(blanked.map((p) => p.name)).toEqual(['fa', 'fab']);
    const [fa, fab] = blanked.map((p) => p.icons!.icons);
    expect(fa.nope).toEqual({ body: '' });
    // Icons and FA5 aliases of the pack are left alone.
    expect(fa.user).not.toEqual({ body: '' });
    expect(fa).not.toHaveProperty('home');
    expect(fab).toEqual({ github: { body: '' } });
    // The blanks go once this diagram is drawn, so the next one gets none of them.
    expect(restored.map((p) => p.name)).toEqual(['fa', 'fab']);
    const [faAfter, fabAfter] = restored.map((p) => p.icons!.icons);
    expect(faAfter).not.toHaveProperty('nope');
    expect(faAfter.user).toBe(fa.user);
    expect(fabAfter).toEqual({});
  });

  // A draw found stale after any await goes no further. `at` is the call that first says stale;
  // the rest is how far the draw had got by then.
  it.each([
    ['loading Mermaid', 1, 0, 0, 1],
    ['the block before', 2, 0, 0, 1],
    ['parsing', 3, 1, 0, 1],
    ['the first render', 4, 1, 1, 1],
    ['blanking icons', 5, 1, 1, 3],
    ['the second render', 6, 1, 2, 3],
  ])('draws nothing when stale after %s', async (_, at, parses, renders, registrations) => {
    const { drawDiagrams } = await fresh();
    const src = 'A[fa:fa-nope]';
    mm.iconWarning = src;
    const root = doc(src);
    let calls = 0;
    await drawDiagrams(root, 'light', () => ++calls >= at);
    expect([mm.parses, mm.renders.length, mm.packs.length]).toEqual([parses, renders, registrations]);
    expect(root.querySelector('svg')).toBeNull();
    expect(root.querySelector('.mmd-err')).toBeNull();
  });

  it('draws nothing when stale after loading icons that need no blank', async () => {
    const { drawDiagrams } = await fresh();
    const src = 'A[fa:fa-user]';
    mm.iconWarning = src;
    const root = doc(src);
    let calls = 0;
    await drawDiagrams(root, 'light', () => ++calls >= 5);
    expect(mm.renders).toHaveLength(1);
    expect(root.querySelector('svg')).toBeNull();
  });

  it('shows no error when a render fails once stale', async () => {
    const { drawDiagrams } = await fresh();
    mm.fail = true;
    const root = doc('graph TD');
    let calls = 0;
    await drawDiagrams(root, 'light', () => ++calls >= 4);
    expect(mm.renders).toHaveLength(1);
    expect(root.querySelector('.mmd-err')).toBeNull();
  });

  const failImportOnce = () => {
    let failed = false;
    vi.doMock('@mermaid-js/plugin-math', () => {
      if (!failed) {
        failed = true;
        throw new Error('chunk failed to load');
      }
      return { math: { id: 'math' } };
    });
  };

  it.each([
    ['registration', () => void (mm.failRegister = true), 2],
    ['plugin import', failImportOnce, 1],
  ])('retries after a failed %s', async (_, breakLoad, registrations) => {
    breakLoad();
    const { drawDiagrams } = await fresh();
    const root = doc('graph TD');
    await drawDiagrams(root, 'light', live);
    expect(root.querySelector('.mmd-err')?.textContent).toBe("Couldn't load Mermaid.");
    expect(mm.renders).toEqual([]);

    await drawDiagrams(root, 'light', live);
    expect(root.querySelector('.mmd-err')).toBeNull();
    expect(root.querySelector('.mmd-out svg')).not.toBeNull();
    expect(mm.registered).toHaveLength(registrations);
  });
});
