// The real Mermaid and plugins, loaded and configured by the app's own code. Nothing of
// Mermaid's is mocked here and no plugin is registered here, so a lost registration fails.
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import pack from '@iconify-json/fa6-solid/icons.json';
import { setPrefixForTest } from '../../app/prefix';
import { drawDiagrams } from './mermaid';
import { isServMediaUrl } from './render';

/** The app's icon pack module, watched: whether it was imported, and a switch that breaks it. */
const faPack = vi.hoisted(() => ({ imports: 0, broken: false }));
vi.mock('./fa-pack', async (importOriginal) => {
  faPack.imports++;
  const real = await importOriginal<typeof import('./fa-pack')>();
  return {
    get default() {
      if (faPack.broken) throw new Error('chunk failed');
      return real.default;
    },
  };
});

/** Every image source a draw would have made a browser fetch. */
const requested: string[] = [];
const imageSrc = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, 'src')!;
/** Notes the images that are put in the page: a browser fetches them from then on. */
const inPage = new MutationObserver((records) => note(records));
function note(records: MutationRecord[]) {
  for (const node of records.flatMap((r) => [...r.addedNodes])) {
    if (!(node instanceof Element)) continue;
    for (const el of [node, ...node.querySelectorAll('img, image')]) {
      const src = el.localName === 'img' ? el.getAttribute('src') : el.localName === 'image' ? el.getAttribute('href') : null;
      if (src != null) requested.push(src);
    }
  }
}

beforeAll(() => {
  // jsdom prints "Not implemented" on every call. Without a canvas Mermaid measures from its own tables.
  HTMLCanvasElement.prototype.getContext = () => null;
  // jsdom loads no images, so it fires neither `load` nor `error`, and the HTML labels plugin waits
  // for one of them before it draws. A source set by script is also a request.
  Object.defineProperty(HTMLImageElement.prototype, 'src', {
    ...imageSrc,
    set(this: HTMLImageElement, v: string) {
      imageSrc.set!.call(this, v);
      requested.push(v);
      queueMicrotask(() => this.dispatchEvent(new Event('error')));
    },
  });
  inPage.observe(document.body, { subtree: true, childList: true });
});

afterAll(() => {
  Object.defineProperty(HTMLImageElement.prototype, 'src', imageSrc);
  inPage.disconnect();
});

/** The `/__serv/` sources fetched since the last call. */
function servRequests(): string[] {
  note(inPage.takeRecords());
  return requested.splice(0).filter((src) => isServMediaUrl(src));
}

/** The block the Markdown viewer builds for a ```mermaid fence. */
function block(src: string): HTMLElement {
  const b = document.createElement('div');
  b.className = 'mmd';
  b.setAttribute('data-mermaid', '');
  b.innerHTML = '<span class="tag">mermaid</span><pre class="mmd-src"><code></code></pre>';
  b.querySelector('code')!.textContent = src + '\n';
  return b;
}

async function draw(src: string, theme: 'light' | 'dark' = 'light'): Promise<HTMLElement> {
  const root = document.createElement('div');
  const b = block(src);
  root.append(b);
  await drawDiagrams(root, theme, () => false);
  return b;
}

/** Draws a diagram that must succeed, and returns its output element. */
async function drawn(src: string, theme: 'light' | 'dark' = 'light'): Promise<HTMLElement> {
  const b = await draw(src, theme);
  expect(b.querySelector('.mmd-err')?.textContent ?? '').toBe('');
  expect(b).toHaveClass('ok');
  return b.querySelector<HTMLElement>('.mmd-out')!;
}

const paths = (out: Element) => [...out.querySelectorAll('path')].map((p) => p.getAttribute('d'));
const iconPath = (name: keyof typeof pack.icons) => pack.icons[name].body.match(/ d="([^"]+)"/)![1];

/** Everything in a drawn diagram that could run script or embed content. */
function violations(root: Element): string[] {
  const found: string[] = [];
  for (const el of [root, ...root.querySelectorAll('*')]) {
    const tag = el.localName.toLowerCase();
    if (['script', 'iframe', 'object', 'embed', 'style', 'form', 'input', 'video', 'audio', 'source', 'picture', 'link', 'base', 'meta'].includes(tag)) found.push(`<${tag}>`);
    for (const { name, value } of el.attributes) {
      const n = name.toLowerCase();
      // Browsers ignore control characters and spaces in a scheme.
      const v = value.replace(/[\u0000- ]/g, '').toLowerCase();
      if (n.startsWith('on')) found.push(`<${tag} ${n}>`);
      else if (['href', 'xlink:href', 'src'].includes(n)) {
        if (/^(javascript|vbscript|data):/.test(v) && !/^data:image\/(png|jpeg|gif|webp)[;,]/.test(v))
          found.push(`<${tag} ${n}="${value}">`);
      } else if (/url\((?!#)|@import|javascript:/.test(v) && !n.startsWith('aria-') && !n.startsWith('data-'))
        found.push(`<${tag} ${n}="${value}">`);
    }
  }
  return found;
}

const FLOW = 'flowchart LR\n  A[Start] --> B[End]';

describe('Mermaid with its plugins', { timeout: 30_000 }, () => {
  // The icon tests depend on this order: the pack stays loaded once a diagram has used it.
  it('does not load the icon pack for a diagram with no icon', async () => {
    await drawn(FLOW);
    expect(faPack.imports).toBe(0);
  });

  it('keeps the diagram when the icon pack fails to load, and draws the icon the next time', async () => {
    const src = 'flowchart LR\n  A["fa:fa-user Me"]';
    faPack.broken = true;
    const failed = await drawn(src);
    expect(failed.textContent).toContain('fa:fa-user');
    expect(paths(failed)).not.toContain(iconPath('user'));

    faPack.broken = false;
    const retried = await drawn(src);
    expect(retried.textContent).not.toContain('fa:fa-');
    expect(paths(retried)).toContain(iconPath('user'));
  });

  it.each([
    ['fa:fa-user', 'user'],
    ['fas:fa-user', 'user'],
    // A Font Awesome 5 name, which the pack has only through the alias map.
    ['fa:fa-home', 'house'],
  ] as const)('draws %s as an icon', async (label, name) => {
    const out = await drawn(`flowchart LR\n  A["${label} Me"]`);
    expect(out.textContent).not.toContain(':fa-');
    expect(out.textContent).toContain('Me');
    expect(paths(out)).toContain(iconPath(name));
    expect(faPack.imports).toBe(1);
  });

  it.each(['fa:fa-nope-nope', 'fab:fa-github'])('draws %s blank rather than as text', async (label) => {
    const out = await drawn(`flowchart LR\n  A["${label} Me"]`);
    expect(out.textContent).not.toContain(':fa-');
    expect(out.textContent).toContain('Me');
  });

  it('draws math', async () => {
    const out = await drawn('flowchart LR\n  A["$$x^2$$"]');
    expect(out.querySelector('[role="math"]')).not.toBeNull();
    expect(out.textContent).not.toContain('$$');
  });

  it('draws the hand-drawn look', async () => {
    const plain = paths(await drawn(FLOW)).length;
    const sketched = paths(await drawn(`---\nconfig:\n  look: handDrawn\n---\n${FLOW}`)).length;
    expect(sketched).toBeGreaterThan(plain);
  });

  it("draws with Mermaid 12's colours in both themes", async () => {
    const light = (await drawn(FLOW)).innerHTML.toLowerCase();
    expect(light).toContain('#ececff');
    expect(light).not.toContain('#1f2020');
    const dark = (await drawn(FLOW, 'dark')).innerHTML.toLowerCase();
    expect(dark).toContain('#1f2020');
    expect(dark).not.toContain('#ececff');
  });

  it('keeps the source and shows the error for an invalid diagram', async () => {
    const b = await draw('flowchart LR\n  A[');
    expect(b).not.toHaveClass('ok');
    expect(b.querySelector('.mmd-src')!.textContent).toBe('flowchart LR\n  A[\n');
    expect(b.querySelector('.mmd-src ~ .mmd-err')!.textContent).not.toBe('');
    expect(b.querySelector('svg')).toBeNull();
  });
});

describe("Mermaid 12's look", { timeout: 30_000 }, () => {
  const GANTT = 'gantt\n  dateFormat YYYY-MM-DD\n  section S\n  T :a1, 2026-01-01, 3d';
  const withConfig = (config: string, src: string) => `---\nconfig:\n  ${config}\n---\n${src}`;
  const style = (out: Element) => out.querySelector('svg')!.getAttribute('style')!;
  const variable = (out: Element, name: string) => style(out).match(new RegExp(`var\\(--mermaid-${name},([^;]*)\\)(;|$)`))?.[1];
  /** The arrowhead's length, from its tip to its back, on a left-to-right edge. */
  const arrowLength = (out: Element) => {
    const [tip, back] = [...out.querySelector('.edgePaths path.marker')!.getAttribute('d')!.matchAll(/(-?[\d.]+),/g)].map((m) => Number(m[1]));
    return tip - back;
  };

  it.each([
    ['light', '#8a90dd', 'rgba(102, 102, 255, 0.49)'],
    ['dark', 'hsl(180, 1.5873015873%, 35.3529411765%)', 'hsl(52.9411764706, 28.813559322%, 58.431372549%)'],
  ] as const)('gives a gantt chart its colours in the %s theme', async (theme, task, section) => {
    const out = await drawn(GANTT, theme);
    expect(variable(out, 'taskBkgColor')).toBe(task);
    expect(variable(out, 'sectionBkgColor')).toBe(section);
    // Mermaid 12's axis lines took the text colour.
    expect(variable(out, 'gridColor')).toBe('currentColor');
  });

  it.each([
    ['light', 'white'],
    ['dark', 'hsl(28.5714285714, 17.3553719008%, 86.2745098039%)'],
  ] as const)('keeps the text on a critical task as it was in the %s theme', async (theme, color) => {
    const out = await drawn(GANTT.replace('T :a1,', 'T :crit, a1,'), theme);
    expect(variable(out, 'critTextColor')).toBe(color);
  });

  it("leaves a diagram's own theme alone", async () => {
    const out = await drawn(withConfig('theme: forest', GANTT));
    expect(variable(out, 'taskBkgColor')).not.toBe('#8a90dd');
  });

  it("lets a diagram's own theme variable win", async () => {
    const out = await drawn(withConfig('themeVariables:\n    taskBkgColor: "#abcdef"', GANTT));
    expect(variable(out, 'taskBkgColor')).toBe('#abcdef');
  });

  it('shadows nodes and lengthens arrowheads, diagram by diagram', async () => {
    const flow = await drawn(FLOW);
    expect(style(flow)).toContain('drop-shadow(1px 2px 2px');
    expect(arrowLength(flow)).toBeCloseTo(10.5);
    // The config of the diagram before must not carry over.
    const sketched = await drawn(withConfig('look: handDrawn', FLOW));
    expect(style(sketched)).not.toContain('drop-shadow(');
    // v13's own, shorter one.
    expect(arrowLength(sketched)).toBeCloseTo(8);
    const sequence = await drawn('sequenceDiagram\n  A->>B: hi');
    expect(style(sequence)).not.toContain('drop-shadow(');
  });
});

describe('diagram layouts', { timeout: 30_000 }, () => {
  // A cycle over a diamond, which the three engines lay out differently.
  const EDGES = '  A --> B\n  A --> C\n  B --> D\n  C --> D\n  D --> A';
  const viewBox = async (src: string) => (await drawn(src)).querySelector('svg')!.getAttribute('viewBox');

  // Without its plugin Mermaid draws a named layout with its own engine, with a warning only.
  it.each([
    ['layout: grid', `---\nconfig:\n  layout: grid\n---\nflowchart TD\n${EDGES}`],
    ['layout: elk', `---\nconfig:\n  layout: elk\n---\nflowchart TD\n${EDGES}`],
    ['flowchart-elk', `flowchart-elk TD\n${EDGES}`],
  ])('draws %s with its own engine', async (_, src) => {
    expect(await viewBox(src)).not.toBe(await viewBox(`flowchart TD\n${EDGES}`));
  });
});

describe('Mermaid at the strict security level', { timeout: 30_000 }, () => {
  it('has a check that finds hostile markup', () => {
    const div = document.createElement('div');
    div.innerHTML =
      '<svg><script></script><style></style><rect onclick="x()" style="fill:url(/a)"></rect>' +
      '<a href=" Java\tScript:x()"></a><image href="data:image/svg+xml,x"></image></svg>';
    expect(violations(div)).toHaveLength(6);
  });

  it.each([
    ['a script and an error handler in labels', 'flowchart LR\n  A["<script>alert(1)</script>"] --> B["<img src=x onerror=alert(1)>"]'],
    ['a click handler on a tag', 'flowchart LR\n  A["<b onclick=alert(1)>bold</b>"]'],
    ['a javascript: anchor in a label', "flowchart LR\n  A[\"<a href='javascript:alert(1)'>go</a>\"]"],
    ['click to javascript:', 'flowchart LR\n  A[Go]\n  click A "javascript:alert(1)"'],
    ['click href in mixed case', 'flowchart LR\n  A[Go]\n  click A href "JaVaScRiPt:alert(1)"'],
    ['click to a data: page', 'flowchart LR\n  A[Go]\n  click A "data:text/html,<script>alert(1)</script>"'],
    ['click to a callback', 'flowchart LR\n  A --> B\n  click B call alert()'],
    ['a Markdown link to javascript:', 'flowchart LR\n  A["`[go](javascript:alert(1))`"]'],
    ['a sequence actor link', 'sequenceDiagram\n  participant A\n  link A: x @ javascript:alert(1)\n  A->>A: hi'],
    ['class diagram click and link', 'classDiagram\n  class A\n  class B\n  click A href "javascript:alert(1)"\n  link B "javascript:alert(1)"'],
    [
      'an init directive that loosens security',
      '%%{init: {"securityLevel":"loose","themeCSS":"rect { fill: url(javascript:alert(1)) }"}}%%\n' +
        'flowchart LR\n  A["<script>alert(1)</script>"]\n  click A "javascript:alert(1)"',
    ],
    ['a javascript: image', "flowchart LR\n  A[\"<img src='javascript:alert(1)'>\"]"],
    [
      'an SVG data: image',
      "flowchart LR\n  A[\"<img src='data:image/svg+xml,<svg xmlns=%22http://www.w3.org/2000/svg%22 onload=%22alert(1)%22/>'>\"]",
    ],
  ])('stays inert with %s', async (_, src) => {
    expect(violations(await drawn(src))).toEqual([]);
  });

  it('keeps a safe link', async () => {
    const out = await drawn('flowchart LR\n  A[Go]\n  click A "https://example.com/safe"');
    expect(out.querySelector('a')?.getAttribute('href')).toBe('https://example.com/safe');
    expect(violations(out)).toEqual([]);
  });
});

describe('images in a diagram label', { timeout: 30_000 }, () => {
  const sources = (out: Element) =>
    [...out.querySelectorAll('image, img')].map((i) => i.getAttribute('href') ?? i.getAttribute('xlink:href') ?? i.getAttribute('src'));
  const label = (src: string) => `flowchart LR\n  A["<img src='${src}'>"]`;

  // The browser fetches a drawn <image> by itself, and Mermaid's SVG never meets the Markdown sanitizer.
  it.each([
    ['a path', label('/__serv/download?path=/big')],
    ['a relative path', label('__serv/download')],
    ['an absolute URL', label(`${location.origin}/__serv/thumb`)],
    ['an encoded path', label('/%5f_serv/download')],
    ['a path with dot segments', label('/x/../__serv/download')],
    ['an image shape', 'flowchart LR\n  A@{ img: "/__serv/download", label: "x", w: 60, h: 60 }'],
    ['a sequence actor', "sequenceDiagram\n  participant A as <img src='/__serv/download'>\n  A->>A: hi"],
  ])('has no /__serv/ source from %s', async (_, src) => {
    servRequests();
    const found = sources(await drawn(src));
    expect(found.length).toBeGreaterThan(0);
    expect(found.filter((s) => s != null)).toEqual([]);
    expect(servRequests()).toEqual([]);
  });

  it('has no /__serv/ source under a path prefix', async () => {
    setPrefixForTest('/files');
    try {
      expect(sources(await drawn(label('/files/__serv/thumb')))).toEqual([null]);
    } finally {
      setPrefixForTest(null);
    }
  });

  it.each(['pic.png', 'https://example.com/__serv/a.png', 'data:image/png;base64,iVBORw0KGgo='])('keeps %s', async (src) => {
    expect(sources(await drawn(label(src)))).toEqual([src]);
  });

  it('removes the source before the image is in the page, where it would be fetched', async () => {
    const root = document.createElement('div');
    root.append(block(label('/__serv/download')));
    const changed: MutationRecord[] = [];
    const observer = new MutationObserver((records) => changed.push(...records));
    observer.observe(root, { subtree: true, childList: true, attributes: true, attributeFilter: ['href'] });
    await drawDiagrams(root, 'light', () => false);
    changed.push(...observer.takeRecords());
    observer.disconnect();
    expect(root.querySelector('image')).not.toBeNull();
    expect(changed.filter((r) => r.type === 'attributes')).toEqual([]);
  });
});

describe('HTML in a diagram label', { timeout: 30_000 }, () => {
  const label = (html: string) => `flowchart LR\n  A["${html.replaceAll('"', "'")}"]`;
  const htmlLabel = (out: Element) => out.querySelector('foreignObject .html-label');

  it('draws the tags Mermaid alone would print', async () => {
    const out = await drawn(label('<span style="color:red">red</span> <code>x()</code> <small>s</small><ul><li>one</li></ul>'));
    const html = htmlLabel(out)!;
    expect(html.querySelector('span')!.style.color).toBe('red');
    expect(html.querySelector('code')!.textContent).toBe('x()');
    expect(html.querySelector('small')).not.toBeNull();
    expect(html.querySelector('li')!.textContent).toBe('one');
    expect(out.textContent).not.toContain('<span');
  });

  it('fetches an image, so the request checks below are not vacuous', async () => {
    servRequests();
    await drawn(label('<img src="seen.png">'));
    note(inPage.takeRecords());
    expect(requested).toContain('seen.png');
  });

  it.each([
    ['an image', '<img src="/__serv/a">'],
    ['an image behind dot segments', '<img src="/docs/../__serv/b">'],
    ['an image beside markup', '<b>x</b> <img src="/__serv/c" width=20>'],
    ['a comment', '<!-- <img src="/__serv/d"> -->'],
    ['a textarea', '<textarea><img src="/__serv/e"></textarea>'],
    ['a quote left open', '<img src=\'/__serv/f>'],
    ['a sequence of picture and source', '<picture><source srcset="/__serv/g"><img src="pic.png" srcset="/__serv/h 2x"></picture>'],
    ['a video poster and an image input', '<video poster="/__serv/i"></video><input type="image" src="/__serv/j">'],
    ['an SVG image', '<svg><image href="/__serv/k"/></svg>'],
    ['a background attribute', '<table background="/__serv/l"><tr><td background="/__serv/m">x</td></tr></table>'],
    ['a Markdown image', '`![a](/__serv/n)`'],
  ])('fetches nothing from /__serv/ with %s', async (_, html) => {
    servRequests();
    const out = await drawn(label(html));
    expect(servRequests()).toEqual([]);
    for (const el of out.querySelectorAll('*'))
      for (const { name, value } of el.attributes)
        if (['src', 'srcset', 'poster', 'background', 'style'].includes(name) && value.includes('__serv')) expect.fail(`<${el.localName} ${name}="${value}">`);
    expect(violations(out)).toEqual([]);
  });

  // jsdom's CSS parser isn't a browser's, so this only checks that the plugin never gets the label.
  it.each([
    'background: url(/__serv/o) var(--none,)',
    '--a: u\\72l(/__serv/p); background: var(--a)',
  ])('leaves a label with the style "%s" to Mermaid', async (style) => {
    const out = await drawn(label(`<span style="${style}">x</span>`));
    expect(htmlLabel(out)).toBeNull();
    expect(out.querySelector('[style*="__serv"]')).toBeNull();
  });
});
