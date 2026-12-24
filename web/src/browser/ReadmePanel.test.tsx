import { fireEvent, render, screen } from '@solidjs/testing-library';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../api/types';
import { setPrefixForTest } from '../app/prefix';
import { syncRoute } from '../app/router';
import { theme } from '../app/theme';
import ReadmePanel from './ReadmePanel';
import { README_MAX, resetReadme, type Readme } from './readme';
import { enhance, renderMarkdown } from '../viewers/markdown/article';

// Wrap the article module so tests can count renders and enhances, and make a render throw.
vi.mock('../viewers/markdown/article', async (orig) => {
  const a = await orig<typeof import('../viewers/markdown/article')>();
  return { ...a, renderMarkdown: vi.fn(a.renderMarkdown), enhance: vi.fn(a.enhance) };
});

vi.mock('mermaid', () => ({
  default: {
    initialize: () => {},
    render: async (id: string) => ({ svg: `<svg id="${id}"><g/></svg>`, warnings: [] }),
    parse: async () => ({ diagramType: 'flowchart-v2', config: {}, warnings: [] }),
    registerPlugins: async () => {},
    registerIconPacks: () => {},
  },
}));
vi.mock('@mermaid-js/plugin-math', () => ({ math: { id: 'math' } }));
vi.mock('@mermaid-js/plugin-hand-drawn', () => ({ handDrawn: { id: 'hand-drawn' } }));
vi.mock('@mermaid-js/plugin-icons', () => ({ icons: { id: 'icons' } }));
vi.mock('@mermaid-js/plugin-html-labels', () => ({ htmlLabels: { id: 'html-labels' } }));
vi.mock('@mermaid-js/layout-grid', () => ({ default: { id: 'grid' } }));
vi.mock('@mermaid-js/layout-elk', () => ({ default: { id: 'elk' } }));

function file(name: string, over: Partial<Entry> = {}, dir = '/docs/'): Entry {
  const markdown = /\.(md|markdown|mdx)$/i.test(name);
  return {
    name,
    path: dir + name,
    kind: markdown ? 'markdown' : 'text',
    mime: markdown ? 'text/markdown' : 'text/plain',
    size: 100,
    mtime: 1,
    isDir: false,
    isSymlink: false,
    hidden: false,
    ...over,
  };
}

const md = (over: Partial<Entry> = {}, dir = '/docs/'): Readme => ({ entry: file('README.md', over, dir), format: 'markdown' });
const txt = (name = 'README', over: Partial<Entry> = {}): Readme => ({ entry: file(name, over), format: 'text' });

function serve(body: string | (() => Response) = '') {
  const f = vi.fn(async (_url: string) => (typeof body === 'string' ? new Response(body) : body()));
  vi.stubGlobal('fetch', f);
  return f;
}

const settle = async () => {
  for (let i = 0; i < 8; i++) {
    await new Promise((r) => setTimeout(r, 0));
    flush();
  }
};

async function mount(readme: Readme, active = true) {
  const r = render(() => <ReadmePanel readme={readme} active={active} />);
  await settle();
  return r;
}

const body = (c: HTMLElement) => c.querySelector<HTMLElement>('.readme-bd')!;

// The first import pulls in markdown-it, DOMPurify and Shiki; keep that out of the timing.
beforeAll(async () => {
  await import('../viewers/markdown/article');
});

beforeEach(() => {
  localStorage.clear();
  resetReadme();
  history.replaceState(null, '', '/docs/');
  syncRoute();
  theme().setMode('light');
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.mocked(renderMarkdown).mockClear();
  vi.mocked(enhance).mockClear();
});

describe('markdown README', () => {
  it('renders a heading, a table and a fenced block, with the name linking to the viewer', async () => {
    serve('# Title\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```js\nconst x = 1;\n```\n');
    const { container } = await mount(md());
    expect(container.querySelector('h1')?.textContent).toContain('Title');
    expect(container.querySelectorAll('table th')).toHaveLength(2);
    expect(container.querySelector('pre.fence code')?.textContent).toContain('const x = 1;');
    const link = screen.getByText('README.md');
    expect(link.getAttribute('href')).toBe('/docs/README.md?view');
    expect(container.querySelector('section.readme')?.getAttribute('aria-label')).toBe('README.md');
  });

  it('fetches the raw file URL', async () => {
    const f = serve('hi');
    await mount(md({ path: '/a b/README.md' }, '/a b/'));
    expect(f.mock.calls[0][0]).toBe('/a%20b/README.md');
  });
});

describe('sanitizing', () => {
  it('leaves no script, iframe, form, handler or javascript: URL in the panel', async () => {
    serve(
      [
        '# Hi',
        '<script>window.__pwn = 1</script>',
        '<iframe src="https://evil.example"></iframe>',
        '<form action="/x"><input name="a"></form>',
        '<img src="x.png" onerror="window.__pwn = 2">',
        '<a href="javascript:alert(1)" onclick="alert(2)">bad</a>',
        '[md](javascript:alert(3))',
      ].join('\n\n'),
    );
    const { container } = await mount(md());
    const panel = container.querySelector('.readme')!;
    expect(panel.querySelector('script, iframe, form')).toBeNull();
    for (const el of panel.querySelectorAll('*')) {
      for (const a of el.attributes) {
        expect(a.name.startsWith('on')).toBe(false);
        expect(a.value.trim().toLowerCase().startsWith('javascript:')).toBe(false);
      }
    }
    expect((window as unknown as { __pwn?: number }).__pwn).toBeUndefined();
  });
});

describe('links', () => {
  it('resolves relative images, links and external links against the folder', async () => {
    serve(
      '![a](img/a.png)\n\n![up](../x.png)\n\n[file](notes/b.md)\n\n[folder](sub/)\n\n[ext](https://example.com/p)',
    );
    const { container } = await mount(md());
    const imgs = [...container.querySelectorAll('img')].map((i) => i.getAttribute('src'));
    expect(imgs).toEqual(['/docs/img/a.png', '/x.png']);
    expect(screen.getByText('file').getAttribute('href')).toBe('/docs/notes/b.md?view');
    expect(screen.getByText('folder').getAttribute('href')).toBe('/docs/sub/');
    const ext = screen.getByText('ext');
    expect(ext.getAttribute('target')).toBe('_blank');
    expect(ext.getAttribute('rel')).toBe('noopener noreferrer');
  });

  it('navigates in-app on a relative link, without a page load', async () => {
    serve('[next](next.md)');
    const push = vi.spyOn(history, 'pushState');
    await mount(md());
    fireEvent.click(screen.getByText('next'));
    expect(location.pathname + location.search).toBe('/docs/next.md?view');
    expect(push).toHaveBeenCalled();
  });

  it('opens a slash-less link to a listing folder in the browser, not the viewer', async () => {
    serve('[sub](sub)\n\n[plain](notes)\n\n[spaced](a%20b%23c)\n\n[slashed](a%20b%23c/)');
    const dirs = new Set(['/docs/sub', '/docs/a b#c']);
    const open = vi.fn();
    render(() => <ReadmePanel readme={md()} active dirs={dirs} onOpenFile={open} />);
    await settle();
    const hrefs = ['sub', 'plain', 'spaced', 'slashed'].map((t) => screen.getByText(t).getAttribute('href'));
    expect(hrefs).toEqual(['/docs/sub?view', '/docs/notes?view', '/docs/a%20b%23c?view', '/docs/a%20b%23c/']);

    fireEvent.click(screen.getByText('sub'));
    expect(location.pathname + location.search).toBe('/docs/sub/');
    history.replaceState(null, '', '/docs/');
    syncRoute();
    fireEvent.click(screen.getByText('spaced'));
    expect(location.pathname + location.search).toBe('/docs/a%20b%23c/');
    expect(open).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText('slashed'));
    expect(location.pathname + location.search).toBe('/docs/a%20b%23c/');
    expect(open).not.toHaveBeenCalled();

    // Not one of the folders: still a file, so the viewer.
    fireEvent.click(screen.getByText('plain'));
    expect(location.pathname + location.search).toBe('/docs/notes?view');
    expect(open).toHaveBeenCalledTimes(1);
  });

  it('fetches and routes links under a path prefix', async () => {
    setPrefixForTest('/files');
    try {
      history.replaceState(null, '', '/files/docs/');
      syncRoute();
      const f = serve('[sub](sub)\n\n[plain](notes)');
      const dirs = new Set(['/docs/sub']);
      const open = vi.fn();
      render(() => <ReadmePanel readme={md()} active dirs={dirs} onOpenFile={open} />);
      await settle();
      expect(f.mock.calls[0][0]).toBe('/files/docs/README.md');
      expect(screen.getByText('sub').getAttribute('href')).toBe('/files/docs/sub?view');

      fireEvent.click(screen.getByText('sub'));
      expect(location.pathname + location.search).toBe('/files/docs/sub/');
      expect(open).not.toHaveBeenCalled();
      history.replaceState(null, '', '/files/docs/');
      syncRoute();
      fireEvent.click(screen.getByText('plain'));
      expect(location.pathname + location.search).toBe('/files/docs/notes?view');
      expect(open).toHaveBeenCalledTimes(1);
    } finally {
      setPrefixForTest(null);
    }
  });

  it('keeps a slash-less folder link as a viewer link without the listing folders', async () => {
    serve('[sub](sub)');
    await mount(md());
    fireEvent.click(screen.getByText('sub'));
    expect(location.pathname + location.search).toBe('/docs/sub?view');
  });

  it('does not tell the browser about a heading link or a folder link', async () => {
    serve('[jump](#s)\n\n[folder](sub/)\n\n## S');
    const open = vi.fn();
    const { container } = render(() => <ReadmePanel readme={md()} active onOpenFile={open} />);
    await settle();
    container.querySelector('h2')!.scrollIntoView = vi.fn();
    fireEvent.click(screen.getByText('jump'));
    fireEvent.click(screen.getByText('folder'));
    expect(open).not.toHaveBeenCalled();
  });

  it('leaves ?download and ?raw links to the browser, with no in-app navigation', async () => {
    serve('[zip](archive.zip?download)\n\n[raw](pic.png?raw)');
    const push = vi.spyOn(history, 'pushState');
    const { container } = await mount(md());
    for (const t of ['zip', 'raw']) {
      const a = screen.getByText(t);
      expect(a.hasAttribute('data-internal')).toBe(false);
      expect(a.hasAttribute('data-external')).toBe(true);
    }
    // The router's own handler skips data-external; here, nothing in the panel prevents the click.
    const ev = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 });
    container.addEventListener('click', (e) => e.preventDefault(), { once: true });
    screen.getByText('zip').dispatchEvent(ev);
    expect(push).not.toHaveBeenCalled();
    expect(location.pathname + location.search).toBe('/docs/');
  });

  it('drops images that point at /__serv/ routes', async () => {
    const f = serve('![a](/__serv/download?path=/big)\n\n![b](/__serv/api/size?path=/)\n\n![ok](pic.png)');
    const { container } = await mount(md());
    expect([...container.querySelectorAll('img')].map((i) => i.getAttribute('src'))).toEqual([null, null, '/docs/pic.png']);
    expect(f.mock.calls.map((c) => c[0])).toEqual(['/docs/README.md']);
  });

  it('scrolls a #heading link to the heading and leaves the URL alone', async () => {
    serve('[jump](#section)\n\n## Section\n');
    const push = vi.spyOn(history, 'pushState');
    const { container } = await mount(md());
    const scroll = vi.fn();
    container.querySelector('h2')!.scrollIntoView = scroll;
    fireEvent.click(screen.getByText('jump'));
    expect(scroll).toHaveBeenCalled();
    expect(location.hash).toBe('');
    expect(push).not.toHaveBeenCalled();
  });
});

describe('plain README', () => {
  it.each(['README', 'README.txt'])('sets %s as text, never as HTML or Markdown', async (name) => {
    const text = '# not a heading\n<script>alert(1)</script>\n  +--+\n  |ok|\n  +--+';
    serve(text);
    const { container } = await mount(txt(name));
    const pre = container.querySelector('pre.readme-txt')!;
    expect(pre.textContent).toBe(text);
    expect(container.querySelector('script, h1, article')).toBeNull();
  });
});

describe('collapse', () => {
  it('flips aria-expanded, hides the body and persists the choice', async () => {
    serve('hello');
    const { container } = await mount(md());
    const btn = container.querySelector<HTMLButtonElement>('button[aria-expanded]')!;
    expect(btn.getAttribute('aria-expanded')).toBe('true');
    expect(body(container).hidden).toBe(false);
    fireEvent.click(btn);
    flush();
    expect(btn.getAttribute('aria-expanded')).toBe('false');
    expect(body(container).hidden).toBe(true);
    expect(localStorage.getItem('serv:readme')).toBe('0');
    fireEvent.click(btn);
    flush();
    expect(btn.getAttribute('aria-expanded')).toBe('true');
    expect(localStorage.getItem('serv:readme')).toBe('1');
  });

  it('makes no request while collapsed, and one once expanded', async () => {
    localStorage.setItem('serv:readme', '0');
    resetReadme();
    const f = serve('hello');
    const { container } = await mount(md());
    expect(f).not.toHaveBeenCalled();
    expect(screen.getByText('README.md')).toBeTruthy();
    fireEvent.click(container.querySelector('button[aria-expanded]')!);
    await settle();
    expect(f).toHaveBeenCalledTimes(1);
  });
});

describe('loading rules', () => {
  it('makes no request when inactive', async () => {
    const f = serve('hello');
    await mount(md(), false);
    expect(f).not.toHaveBeenCalled();
  });

  it('keeps what is rendered when it turns inactive', async () => {
    serve('# Kept');
    const [active, setActive] = createSignal(true);
    const { container } = render(() => <ReadmePanel readme={md()} active={active()} />);
    await settle();
    expect(container.querySelector('h1')?.textContent).toContain('Kept');
    setActive(false);
    await settle();
    expect(container.querySelector('h1')?.textContent).toContain('Kept');
  });

  it('shows a note with the viewer link for an entry over the cap, with no request', async () => {
    const f = serve('x');
    const { container } = await mount(md({ size: README_MAX + 1 }));
    expect(f).not.toHaveBeenCalled();
    const note = container.querySelector('[data-readme-note=large]')!;
    expect(note.textContent).toContain('too large to show here');
    expect(note.querySelector('a')?.getAttribute('href')).toBe('/docs/README.md?view');
  });

  it('shows the failure note when the fetch fails', async () => {
    serve(() => new Response('no', { status: 500 }));
    const { container } = await mount(md());
    const note = container.querySelector('[data-readme-note=failed]')!;
    expect(note.textContent).toContain("Couldn't load README.md");
    expect(note.querySelector('a')?.getAttribute('href')).toBe('/docs/README.md?view');
  });

  it('fetches and renders again for a new mtime on the same path', async () => {
    let n = 0;
    const f = serve(() => new Response(`# v${++n}`));
    const [r, setR] = createSignal(md({ mtime: 1 }));
    const { container } = render(() => <ReadmePanel readme={r()} active />);
    await settle();
    expect(container.querySelector('h1')?.textContent).toContain('v1');
    setR(md({ mtime: 2 }));
    await settle();
    expect(f).toHaveBeenCalledTimes(2);
    expect(container.querySelector('h1')?.textContent).toContain('v2');
  });
});

describe('one panel, changing README', () => {
  it('renders Markdown again after markdown, then text, then the same markdown', async () => {
    const bodies: Record<string, string> = {
      '/plain/README': 'just text',
      '/plain/child/README.md': '# Child\n',
    };
    vi.stubGlobal('fetch', vi.fn(async (u: string) => new Response(bodies[decodeURIComponent(u)] ?? '')));
    const child = md({}, '/plain/child/');
    const plain: Readme = { entry: file('README', {}, '/plain/'), format: 'text' };
    const [r, setR] = createSignal<Readme>(child);
    const { container } = render(() => <ReadmePanel readme={r()} active />);
    await settle();
    expect(container.querySelector('h1')?.textContent).toContain('Child');
    setR(plain);
    await settle();
    expect(container.querySelector('pre.readme-txt')?.textContent).toBe('just text');
    expect(container.querySelector('article')).toBeNull();
    setR(child);
    await settle();
    expect(container.querySelector('h1')?.textContent).toContain('Child');
    expect(container.querySelector<HTMLElement>('article')!.hidden).toBe(false);
    expect(container.querySelector('[role=status]')).toBeNull();
  });
});

describe('rendering work', () => {
  it('does not render or enhance again for a new readme object with the same key', async () => {
    serve('# Same\n\n```js\nlet a;\n```\n');
    const [r, setR] = createSignal(md());
    const { container } = render(() => <ReadmePanel readme={r()} active />);
    await settle();
    expect(renderMarkdown).toHaveBeenCalledTimes(1);
    expect(enhance).toHaveBeenCalledTimes(1);
    setR(md());
    await settle();
    setR(md());
    await settle();
    expect(renderMarkdown).toHaveBeenCalledTimes(1);
    expect(enhance).toHaveBeenCalledTimes(1);
    expect(container.querySelector('h1')?.textContent).toContain('Same');
  });

  it('does not render or enhance again when the cached text loads after a collapse and expand', async () => {
    serve('# Same');
    const { container } = await mount(md());
    expect(enhance).toHaveBeenCalledTimes(1);
    const btn = container.querySelector<HTMLButtonElement>('button[aria-expanded]')!;
    fireEvent.click(btn);
    await settle();
    fireEvent.click(btn);
    await settle();
    expect(renderMarkdown).toHaveBeenCalledTimes(1);
    expect(enhance).toHaveBeenCalledTimes(1);
  });

  it('enhances again, without rendering again, when the theme changes', async () => {
    serve('# Same');
    await mount(md());
    theme().setMode('dark');
    await settle();
    expect(renderMarkdown).toHaveBeenCalledTimes(1);
    expect(enhance).toHaveBeenCalledTimes(2);
  });

  it('shows the failure note, not an empty body, when rendering throws', async () => {
    serve('# Boom');
    vi.mocked(renderMarkdown).mockImplementationOnce(() => {
      throw new Error('chunk failed');
    });
    const { container } = await mount(md());
    const note = container.querySelector('[data-readme-note=failed]')!;
    expect(note.textContent).toContain("Couldn't load README.md");
    expect(note.querySelector('a')?.getAttribute('href')).toBe('/docs/README.md?view');
    expect(container.querySelector('[role=status]')).toBeNull();
    expect(container.querySelector<HTMLElement>('article')!.hidden).toBe(true);
  });
});

describe('a changing key', () => {
  it('aborts the in-flight request and ignores its late response', async () => {
    const pending: { signal?: AbortSignal; done: (t: string) => void }[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(
        (_u: string, init?: RequestInit) =>
          new Promise<Response>((resolve) => {
            pending.push({ signal: init?.signal ?? undefined, done: (t) => resolve(new Response(t)) });
          }),
      ),
    );
    const [r, setR] = createSignal(md({ mtime: 1 }));
    const { container } = render(() => <ReadmePanel readme={r()} active />);
    await settle();
    expect(pending).toHaveLength(1);
    setR(md({ mtime: 2 }));
    await settle();
    expect(pending).toHaveLength(2);
    expect(pending[0].signal?.aborted).toBe(true);
    expect(pending[1].signal?.aborted).toBe(false);
    pending[1].done('# New');
    await settle();
    pending[0].done('# Old');
    await settle();
    expect(container.querySelector('h1')?.textContent).toContain('New');
    expect(container.textContent).not.toContain('Old');
  });

  it('ignores an old response that lands before the new one', async () => {
    const pending: ((t: string) => void)[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(() => new Promise<Response>((resolve) => pending.push((t) => resolve(new Response(t))))),
    );
    const [r, setR] = createSignal(md({ mtime: 1 }));
    const { container } = render(() => <ReadmePanel readme={r()} active />);
    await settle();
    setR(md({ mtime: 2 }));
    await settle();
    pending[0]('# Old');
    await settle();
    expect(container.querySelector('h1')).toBeNull();
    pending[1]('# New');
    await settle();
    expect(container.querySelector('h1')?.textContent).toContain('New');
  });
});

describe('styles', () => {
  it('contains paint in the README body', () => {
    const css = readFileSync(join(import.meta.dirname, 'browser.css'), 'utf8');
    const rule = css.split('\n').find((l) => l.startsWith('.readme-bd{'));
    expect(rule).toMatch(/contain:\s*paint/);
  });

  it('draws the hairline once: on the body, not on the header, so a collapsed panel has one edge', () => {
    const css = readFileSync(join(import.meta.dirname, 'browser.css'), 'utf8');
    const rule = (sel: string) => css.split('\n').find((l) => l.startsWith(sel + '{')) ?? '';
    expect(rule('.readme-bd')).toMatch(/border-top:\s*1px/);
    expect(rule('.readme-hd')).not.toMatch(/border-bottom/);
  });
});
