import { dropUndrawnTags, guardServMedia } from './html-labels';
import { isServMediaUrl } from './render';
import { type Parsed, v12Look } from './v12-look';

type Mermaid = (typeof import('mermaid'))['default'];

let mod: Promise<Mermaid> | undefined;

/** The label prefixes the Font Awesome solid pack is registered under. */
const SOLID = ['fa', 'fas'];
const faPack = () => import('./fa-pack').then((f) => f.default);

async function load(): Promise<Mermaid> {
  const [{ default: mermaid }, { math }, { handDrawn }, { icons }, { htmlLabels }, grid, elk] = await Promise.all([
    import('mermaid'),
    import('@mermaid-js/plugin-math'),
    import('@mermaid-js/plugin-hand-drawn'),
    import('@mermaid-js/plugin-icons'),
    import('@mermaid-js/plugin-html-labels'),
    import('@mermaid-js/layout-grid'),
    import('@mermaid-js/layout-elk'),
  ]);
  // The layouts load their engines only for a diagram that names one.
  await mermaid.registerPlugins([math, handDrawn, icons, dropUndrawnTags(guardServMedia(htmlLabels)), grid.default, elk.default]);
  // Mermaid runs a loader only for a diagram that names its pack, and again after one fails.
  mermaid.registerIconPacks(SOLID.map((name) => ({ name, loader: faPack })));
  return mermaid;
}

/**
 * Imports Mermaid and registers its plugins on first use. A failed chunk load or registration is
 * retried next time.
 */
export function loadMermaid(): Promise<Mermaid> {
  if (!mod) {
    const p = load();
    p.catch(() => {
      if (mod === p) mod = undefined;
    });
    mod = p;
  }
  return mod;
}

/** Mermaid's theme for the app's resolved theme. Its `default` and `dark` are not the v12 colours. */
export const mermaidTheme = (t: 'light' | 'dark') => (t === 'dark' ? ('classic-dark' as const) : ('classic' as const));

/** The config for one diagram: `parsed` is what Mermaid read in it, once it is known. */
function config(theme: 'light' | 'dark', parsed?: Parsed) {
  return {
    startOnLoad: false,
    securityLevel: 'strict' as const,
    theme: mermaidTheme(theme),
    themeVariables: v12Look(theme, parsed),
    suppressErrorRendering: true,
    // Mermaid 12's font.
    fontFamily: '"trebuchet ms", verdana, arial, sans-serif',
    // Draws an <img> in a label. Without it the tag is printed as text.
    imageLabels: true,
  };
}

let seq = 0;
// Mermaid keeps global state while it renders, so draws run one after another.
let queue: Promise<void> = Promise.resolve();

// The icons plugin's pattern for an icon in a label.
const LABEL_ICON = /(fa[bdklrs]?):fa-([\w-]+)/g;

/**
 * Registers a blank icon for each label icon in `src` that no pack has, so it isn't printed as
 * text. Resolves to a function that takes the blanks out again, or to nothing if there are none.
 * One left in would change how a later diagram draws the same name outside a label. Adds none if
 * the solid pack is needed and fails to load, so a later draw can still show it.
 */
async function blankUnknownIcons(m: Mermaid, src: string): Promise<(() => void) | undefined> {
  const found = [...src.matchAll(LABEL_ICON)];
  let solid: Awaited<ReturnType<typeof faPack>> | undefined;
  if (found.some(([, prefix]) => SOLID.includes(prefix))) {
    try {
      solid = await faPack();
    } catch {
      return;
    }
  }
  const blanks = new Map<string, Set<string>>();
  for (const [, prefix, name] of found) {
    const pack = SOLID.includes(prefix) ? solid : undefined;
    if (pack && (Object.hasOwn(pack.icons, name) || Object.hasOwn(pack.aliases ?? {}, name))) continue;
    blanks.set(prefix, (blanks.get(prefix) ?? new Set()).add(name));
  }
  if (!blanks.size) return;
  const packOf = (prefix: string) => (SOLID.includes(prefix) && solid) || { prefix, icons: {} };
  m.registerIconPacks(
    [...blanks].map(([prefix, names]) => {
      const pack = packOf(prefix);
      const empty = Object.fromEntries([...names].map((name) => [name, { body: '' }]));
      return { name: prefix, icons: { ...pack, icons: { ...pack.icons, ...empty } } };
    }),
  );
  return () => m.registerIconPacks([...blanks.keys()].map((prefix) => ({ name: prefix, icons: packOf(prefix) })));
}

// Where Mermaid 12 drew nothing and 13 prints an icon it can't draw: a mindmap's `::icon()` as
// written, and a `?` on a kanban board.
const MINDMAP_ICON_TEXT = '.mindmap-nodes text.mindmap-icon, .mindmap-nodes .mindmap-icon > .mermaid-html-label';
const KANBAN_UNKNOWN_ICON = '.kanban-icon text';

/**
 * The drawn SVG as nodes ready to insert. A label's image keeps its source as written and this SVG
 * never meets the Markdown sanitizer, so a source at a `/__serv/` route is removed here. Parsed in
 * a template, which loads nothing, so no request goes out first.
 */
function toNodes(svg: string): DocumentFragment {
  const t = document.createElement('template');
  t.innerHTML = svg;
  for (const el of t.content.querySelectorAll(MINDMAP_ICON_TEXT)) el.remove();
  for (const el of t.content.querySelectorAll(KANBAN_UNKNOWN_ICON)) el.closest('.kanban-icon')!.remove();
  for (const image of t.content.querySelectorAll('image')) {
    for (const attr of ['href', 'xlink:href']) {
      const v = image.getAttribute(attr);
      if (v != null && isServMediaUrl(v)) image.removeAttribute(attr);
    }
  }
  return t.content;
}

function errorText(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof e === 'string') return e;
  return 'The diagram could not be drawn.';
}

async function draw(blocks: HTMLElement[], theme: 'light' | 'dark', stale: () => boolean) {
  let m: Mermaid;
  try {
    m = await loadMermaid();
  } catch {
    if (!stale()) for (const b of blocks) showError(b, "Couldn't load Mermaid.");
    return;
  }
  if (stale()) return;
  for (const b of blocks) {
    if (stale()) return;
    const src = (b.querySelector('.mmd-src')?.textContent ?? '').replace(/\n$/, '');
    let out = b.querySelector<HTMLElement>('.mmd-out');
    if (!out) {
      out = document.createElement('div');
      out.className = 'mmd-out';
      b.append(out);
    }
    b.querySelector('.mmd-err')?.remove();
    try {
      m.initialize(config(theme));
      // A diagram that doesn't parse is left to `render` to report.
      const parsed = await m.parse(src, { suppressErrors: true });
      if (stale()) return;
      if (parsed) m.initialize(config(theme, parsed));
      const render = () => m.render(`serv-mmd-${++seq}`, src);
      let res = await render();
      if (stale()) return;
      if (res.warnings.some((w) => w.code === 'ICON_NOT_RENDERED')) {
        const unblank = await blankUnknownIcons(m, src);
        try {
          if (stale()) return;
          if (unblank) {
            res = await render();
            if (stale()) return;
          }
        } finally {
          unblank?.();
        }
      }
      // Mermaid has no sanitizer step: it writes the SVG from an allow-list, and the strict security
      // level drops scripts, click callbacks and unsafe URLs.
      out.replaceChildren(toNodes(res.svg));
      // Mermaid's SVG holds no HTML: this puts the labels of the HTML labels plugin in the page,
      // through that plugin's sanitizer.
      res.bindFunctions?.(out);
      b.classList.add('ok');
    } catch (e) {
      if (stale()) return;
      out.replaceChildren();
      showError(b, errorText(e));
    }
  }
}

function showError(b: HTMLElement, msg: string) {
  b.classList.remove('ok');
  b.querySelector('.mmd-err')?.remove();
  const err = document.createElement('div');
  err.className = 'mmd-err';
  err.setAttribute('role', 'alert');
  err.textContent = msg;
  b.append(err);
}

/**
 * Draws every `[data-mermaid]` block under `root`, importing Mermaid only if there is one. A
 * failed diagram keeps its source and shows the error under it.
 */
export function drawDiagrams(root: ParentNode, theme: 'light' | 'dark', stale: () => boolean): Promise<void> {
  const blocks = [...root.querySelectorAll<HTMLElement>('[data-mermaid]')];
  if (!blocks.length) return Promise.resolve();
  const run = queue.then(() => draw(blocks, theme, stale));
  queue = run.catch(() => {});
  return run;
}
