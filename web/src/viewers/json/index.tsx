import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal } from 'solid-js';
import { IconChd, IconCopy } from '../../lib/icons';
import { toast } from '../../lib/toast';
import { createVirtualizer } from '../../lib/virtual';
import { splitLines } from '../code/lines';
import { loadText } from '../table/load';
import type { ViewerProps } from '../types';
import { parseJson, type JsonError } from './parse';
import { Kind, buildTree, collapseAll, countLabel, isContainer, openAll, openToDepth, pathOf, visibleNodes, type Tree } from './tree';
import './json.css';

/** Tree row height, in px. Matches `.jsonv .row` in json.css. */
export const ROW_H = 24;
/** Strings longer than this are cut in the tree; the raw view has them whole. */
const STR_MAX = 300;

type State =
  | { status: 'loading' }
  | { status: 'failed'; message: string }
  | { status: 'invalid'; text: string; error: JsonError }
  | { status: 'ready'; value: unknown; tree: Tree };

const VALUE_CLASS: Record<number, string> = {
  [Kind.String]: 'str',
  [Kind.Number]: 'num',
  [Kind.Bool]: 'bool',
  [Kind.Null]: 'nul',
};

function leafText(k: Kind, v: unknown): string {
  if (k === Kind.String) {
    const s = JSON.stringify(v);
    return s.length > STR_MAX ? s.slice(0, STR_MAX) + '…"' : s;
  }
  return String(v);
}

/** Copies text to the clipboard and says so. */
export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    toast(`Copied ${text}`);
  } catch {
    toast("Couldn't copy to the clipboard", { kind: 'error' });
  }
}

/**
 * Raw text as virtualized lines, so a multi-megabyte document doesn't lay out one huge `<pre>`.
 * Rendered per text, so `lines` is a plain array and the virtualizer's first, untracked read of
 * its options touches no signal. Lines don't wrap, so every row is `ROW_H` tall.
 */
export function RawLines(props: { text: string; attr: 'data-pretty' | 'data-raw-text' }) {
  let scrollEl: HTMLDivElement | undefined;
  const lines = splitLines(props.text);
  const v = createVirtualizer(() => ({
    count: lines.length,
    getScrollElement: () => scrollEl ?? null,
    estimateSize: () => ROW_H,
    overscan: 20,
    initialRect: { width: 1024, height: 720 },
  }));
  return (
    <div
      class="jraw"
      ref={(el) => (scrollEl = el)}
      data-pretty={props.attr === 'data-pretty' ? '' : undefined}
      data-raw-text={props.attr === 'data-raw-text' ? '' : undefined}
    >
      <div class="rin" style={{ height: `${v.totalSize()}px` }}>
        <For each={v.items()} keyed={(it) => it.index}>
          {(it) => (
            <pre class="rl" data-line={it().index + 1} style={{ top: `${it().start}px` }}>
              {lines[it().index] ?? ''}
            </pre>
          )}
        </For>
      </div>
    </div>
  );
}

/**
 * JSON, JSONC and GeoJSON as a collapsible tree. The visible nodes are flattened and virtualized,
 * so large documents stay smooth. Clicking a key copies its path.
 */
export default function JsonViewer(props: ViewerProps) {
  // A signal, not a plain variable: turning Raw off mounts a new `.tree`, and the virtualizer
  // only rebinds its scroll element when its options change.
  const [scrollEl, setScrollEl] = createSignal<HTMLDivElement | null>(null, { ownedWrite: true });

  const [state, setState] = createSignal<State>({ status: 'loading' }, { ownedWrite: true });
  const [open, setOpen] = createSignal<Uint8Array>(new Uint8Array(0), { ownedWrite: true, equals: false });
  const [raw, setRaw] = createSignal(false, { ownedWrite: true });
  const [path, setPath] = createSignal<string | null>(null, { ownedWrite: true });

  let token = 0;
  createEffect(
    () => ({ src: props.src, size: props.entry.size }),
    ({ src, size }) => {
      const my = ++token;
      setState({ status: 'loading' });
      setPath(null);
      loadText(src, size).then(
        ({ text }) => {
          if (my !== token) return;
          const res = parseJson(text);
          if (!res.ok) {
            setState({ status: 'invalid', text, error: res.error });
            return;
          }
          const tree = buildTree(res.value);
          setOpen(openToDepth(tree));
          setState({ status: 'ready', value: res.value, tree });
        },
        (err: unknown) => {
          if (my !== token) return;
          setState({ status: 'failed', message: err instanceof Error ? err.message : String(err) });
        },
      );
    },
  );

  const tree = createMemo(() => {
    const s = state();
    return s.status === 'ready' ? s.tree : null;
  });
  const visible = createMemo(() => {
    const t = tree();
    return t ? visibleNodes(t, open()) : [];
  });
  const pretty = createMemo(() => {
    const s = state();
    return raw() && s.status === 'ready' ? JSON.stringify(s.value, null, 2) : '';
  });

  const toggle = (i: number) => {
    const o = open();
    o[i] = o[i] ? 0 : 1;
    setOpen(o);
  };
  const expandAll = () => {
    const t = tree();
    if (t) setOpen(openAll(t));
  };
  const collapse = () => {
    const t = tree();
    if (t) setOpen(collapseAll(t));
    v.scrollToOffset(0);
  };
  const pickPath = (i: number) => {
    const t = tree();
    if (!t) return;
    const p = pathOf(t, i);
    setPath(p);
    void copyText(p);
  };

  const v = createVirtualizer(() => {
    const list = visible();
    const el = scrollEl();
    return {
      count: list.length,
      getScrollElement: () => el,
      estimateSize: () => ROW_H,
      getItemKey: (i: number) => list[i] ?? i,
      overscan: 16,
      initialRect: { width: 1024, height: 720 },
    };
  });

  const Row = (rp: { tree: Tree; node: number; top: number }) => {
    const t = rp.tree;
    const i = rp.node;
    const k = t.kind[i]!;
    const d = t.depth[i]!;
    const key = t.key[i];
    const container = isContainer(k);
    const isOpen = () => !!open()[i];
    const keyText = typeof key === 'number' ? String(key) : key != null ? JSON.stringify(key) : null;
    return (
      <div
        class={container && !isOpen() ? 'row closed' : 'row'}
        role="treeitem"
        aria-level={d + 1}
        aria-expanded={container ? (isOpen() ? 'true' : 'false') : undefined}
        data-node={i}
        style={{ top: `${rp.top}px`, 'padding-left': `calc(${d} * 18px + ${container ? 0 : 18}px)` }}
        onClick={container ? () => toggle(i) : undefined}
      >
        <Show when={container}>
          <span class="tg">
            <IconChd />
          </span>
        </Show>
        <Show when={keyText !== null}>
          <span
            class="key"
            title="Copy path"
            onClick={(e) => {
              e.stopPropagation();
              pickPath(i);
            }}
            data-key
          >
            {keyText}
          </span>
          <span class="br">: </span>
        </Show>
        <Show
          when={container}
          fallback={
            k === Kind.Close ? (
              <span class="br">{t.kind[t.parent[i]!] === Kind.Array ? ']' : '}'}</span>
            ) : (
              <span class={VALUE_CLASS[k]}>{leafText(k, t.value[i])}</span>
            )
          }
        >
          <span class="br">{k === Kind.Array ? '[' : '{'}</span>
          <Show when={!isOpen()}>
            <span class="cnt" data-count>
              {countLabel(k, t.value[i] as number)} {k === Kind.Array ? ']' : '}'}
            </span>
          </Show>
        </Show>
      </div>
    );
  };

  const st = () => state();

  return (
    <div class="jsonv" data-viewer="json">
      <div class="dtool">
        <button class="btn" onClick={expandAll} disabled={!tree() || raw()} data-expand-all>
          Expand all
        </button>
        <button class="btn" onClick={collapse} disabled={!tree() || raw()} data-collapse-all>
          Collapse all
        </button>
        <button class="btn" aria-pressed={raw() ? 'true' : 'false'} onClick={() => setRaw(!raw())} disabled={!tree()} data-raw>
          Raw
        </button>
        <span class="sp" />
        <Show when={path()}>
          {(p) => (
            <>
              <span class="pathbar" data-path>
                {p()}
              </span>
              <button class="ibtn" aria-label="Copy path" title="Copy path" onClick={() => void copyText(p())}>
                <IconCopy />
              </button>
            </>
          )}
        </Show>
      </div>
      <Show when={st().status === 'loading'}>
        <div class="tmsg">Loading…</div>
      </Show>
      <Show when={st().status === 'failed'}>
        <div class="tmsg" role="alert">
          {(st() as { message: string }).message}
        </div>
      </Show>
      <Show when={st().status === 'invalid' ? (st() as Extract<State, { status: 'invalid' }>) : null}>
        {(s) => (
          <div class="jbad">
            <div class="jerr" role="alert" data-error>
              <b>This isn't valid JSON.</b>
              <span>
                {s().error.message} at line {s().error.line}, column {s().error.column}.
              </span>
            </div>
            <Show when={s()} keyed>
              {(bad: Extract<State, { status: 'invalid' }>) => <RawLines text={bad.text} attr="data-raw-text" />}
            </Show>
          </div>
        )}
      </Show>
      <Show when={tree() && raw() ? pretty() : null} keyed>
        {(text: string) => <RawLines text={text} attr="data-pretty" />}
      </Show>
      <Show when={raw() ? null : tree()} keyed>
        {(t: Tree) => (
          <div class="tree" role="tree" ref={setScrollEl}>
            <div class="tin" style={{ height: `${v.totalSize()}px` }}>
              <For each={v.items()} keyed={(it) => it.key}>
                {(item) => <Row tree={t} node={item().key as number} top={item().start} />}
              </For>
            </div>
          </div>
        )}
      </Show>
    </div>
  );
}
