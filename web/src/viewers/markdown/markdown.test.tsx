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
  renders: [] as string[],
  fail: false,
}));
vi.mock('mermaid', () => {
  mm.imported++;
  return {
    default: {
      initialize: (cfg: { theme?: string; securityLevel?: string }) => mm.init.push(cfg),
      render: async (id: string, src: string) => {
        mm.renders.push(src);
        if (mm.fail) throw new Error('Parse error on line 1');
        return { svg: `<svg id="${id}" data-theme-drawn="${mm.init.at(-1)?.theme}"><g/></svg>` };
      },
    },
  };
});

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
  mm.renders = [];
  mm.fail = false;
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
    expect(d.querySelector('td:nth-child(2)')?.getAttribute('style')).toContain('center');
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

describe('sanitizing', () => {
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
    expect(mm.init.at(-1)).toMatchObject({ securityLevel: 'strict', theme: 'default' });
    expect(container.querySelector('.mmd')?.classList.contains('ok')).toBe(true);

    theme().setMode('dark');
    flush();
    await vi.waitFor(() =>
      expect(container.querySelector('.mmd-out svg')?.getAttribute('data-theme-drawn')).toBe('dark'),
    );
    expect(mm.init.at(-1)).toMatchObject({ securityLevel: 'strict', theme: 'dark' });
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
});
