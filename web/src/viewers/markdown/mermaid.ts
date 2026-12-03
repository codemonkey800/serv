type Mermaid = (typeof import('mermaid'))['default'];

let mod: Promise<Mermaid> | undefined;

/** Imports Mermaid on first use. A failed chunk load is retried next time. */
export function loadMermaid(): Promise<Mermaid> {
  if (!mod) {
    const p = import('mermaid').then((m) => m.default);
    p.catch(() => {
      if (mod === p) mod = undefined;
    });
    mod = p;
  }
  return mod;
}

/** Mermaid's theme for the app's resolved theme. */
export const mermaidTheme = (t: 'light' | 'dark') => (t === 'dark' ? 'dark' : 'default');

let seq = 0;
// Mermaid keeps global state while it renders, so draws run one after another.
let queue: Promise<void> = Promise.resolve();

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
  m.initialize({ startOnLoad: false, securityLevel: 'strict', theme: mermaidTheme(theme), suppressErrorRendering: true });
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
      const { svg } = await m.render(`serv-mmd-${++seq}`, src);
      if (stale()) return;
      // Mermaid's strict security level sanitizes labels and drops scripts and click handlers.
      out.innerHTML = svg;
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
