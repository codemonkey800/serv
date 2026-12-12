import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { UI_HEADERS } from '../../api/client';
import { isAbort } from '../../api/error';
import { resolvedTheme } from '../../app/theme';
import { formatSize } from '../../lib/format';
import { escapeHtml, highlight, langFor, langLabel } from '../../lib/highlight';
import { Icon } from '../../lib/icons';
import { toast } from '../../lib/toast';
import { createVirtualizer } from '../../lib/virtual';
import { observeElementRect } from '@tanstack/virtual-core';
import { copyText } from '../../share';
import { preloadedText } from '../../viewer/preload';
import Fallback from '../fallback';
import { createEditMode } from '../edit/mode';
import { gutterWidth } from '../edit/sync';
import { firstVisibleLine } from '../edit/topline';
import type { ViewerProps } from '../types';
import { clickRange, editorLine, parseLineHash, PLAIN_BYTES, PLAIN_LINES, splitLines, writeLineHash, type LineRange } from './lines';
import './code.css';

/** Files over this are fetched with a Range header for their first 10 MB. */
export const MAX_BYTES = 10 * 1024 * 1024;
// Files over either limit skip highlighting and render plain, virtualized lines (see `./lines`).
export { PLAIN_BYTES, PLAIN_LINES };
export const WRAP_KEY = 'serv:wrap';
const ROW_H = 24;
const PAD = 12;
const INITIAL_RECT = { width: 1024, height: 720 };

interface Loaded {
  src: string;
  text: string;
  truncated: boolean;
}

/** Reads at most `MAX_BYTES` of the body. Zip entries ignore Range, so the cap is applied here too. */
async function readCapped(res: Response): Promise<{ text: string; capped: boolean }> {
  if (!res.body) {
    const t = await res.text();
    return { text: t, capped: false };
  }
  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let got = 0;
  let text = '';
  let capped = false;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = Math.min(value.byteLength, MAX_BYTES - got);
    // stream: true holds back a character cut at the end, so no replacement glyph shows.
    text += dec.decode(value.subarray(0, take), { stream: true });
    got += take;
    if (take < value.byteLength || got >= MAX_BYTES) {
      capped = take < value.byteLength || !(await reader.read()).done;
      await reader.cancel().catch(() => {});
      break;
    }
  }
  if (!capped) text += dec.decode();
  return { text, capped };
}

async function loadText(src: string, size: number, signal: AbortSignal): Promise<Omit<Loaded, 'src'>> {
  const big = size > MAX_BYTES;
  const pre = big ? undefined : preloadedText(src);
  if (pre) {
    try {
      return { text: await pre, truncated: false };
    } catch {
      // The preload failed; fetch it here.
    }
  }
  const res = await fetch(src, { signal, headers: big ? { ...UI_HEADERS, Range: `bytes=0-${MAX_BYTES - 1}` } : UI_HEADERS });
  if (!res.ok) throw new Error(`status ${res.status}`);
  const { text, capped } = await readCapped(res);
  return { text, truncated: big || capped };
}

function loadWrap(): boolean {
  try {
    const v = localStorage.getItem(WRAP_KEY);
    if (v === '1' || v === '0') return v === '1';
  } catch {
    // storage blocked
  }
  // Long lines wrap on phones unless the user chose otherwise.
  return typeof matchMedia === 'function' && matchMedia('(max-width: 700px)').matches;
}

function saveWrap(on: boolean) {
  try {
    localStorage.setItem(WRAP_KEY, on ? '1' : '0');
  } catch {
    // storage blocked
  }
}

function Row(p: { n: number; html: string }) {
  return (
    <>
      <span class="ln" data-n={p.n}>
        {p.n}
      </span>
      <pre innerHTML={p.html} />
    </>
  );
}

interface PlainApi {
  scrollTo: (index: number) => void;
}

/**
 * Big files: unhighlighted lines in a virtualizer. Rendered per text, so `lines` is a plain array
 * and the virtualizer's first, untracked read of its options touches no signal.
 */
function PlainLines(props: {
  lines: string[];
  scrollEl: () => HTMLElement | undefined;
  inRange: (n: number) => boolean;
  bind: (api: PlainApi) => void;
}) {
  const ls = props.lines;
  const v = createVirtualizer(() => ({
    count: ls.length,
    getScrollElement: () => props.scrollEl() ?? null,
    estimateSize: () => ROW_H,
    // Wrapped lines vary in height. An element without layout measures 0, so it keeps the estimate.
    measureElement: (el) => Math.round(el.getBoundingClientRect().height) || ROW_H,
    overscan: 20,
    paddingStart: PAD,
    paddingEnd: PAD,
    initialRect: INITIAL_RECT,
    // A hidden or not-yet-laid-out scroller reports 0 height; keep the last real size instead.
    observeElementRect: (inst, cb) =>
      observeElementRect(inst, (r) => {
        if (r.height) cb(r);
      }),
  }));
  // A scroll asked for before the virtualizer has its scroll element waits until it mounts.
  let mounted = false;
  let pending: number | null = null;
  const scrollTo = (i: number) => v.scrollToIndex(i, { align: 'center' });
  onSettled(() => {
    mounted = true;
    if (pending != null) scrollTo(pending);
    pending = null;
  });
  props.bind({
    scrollTo: (i) => {
      if (mounted) scrollTo(i);
      else pending = i;
    },
  });
  return (
    <div class="vrows" style={{ height: `${v.totalSize()}px` }}>
      <For each={v.items()} keyed={(it) => it.index}>
        {(it) => (
          <div
            class={{ cl: true, hi: props.inRange(it().index + 1) }}
            data-index={it().index}
            data-line={it().index + 1}
            ref={(el) => queueMicrotask(() => el.isConnected && v.measureElement(el))}
            style={{ transform: `translateY(${it().start}px)` }}
          >
            <Row n={it().index + 1} html={escapeHtml(ls[it().index] ?? '')} />
          </div>
        )}
      </For>
    </div>
  );
}

/**
 * Code and plain-text viewer: Shiki highlighting, a line-number gutter with `#L10` / `#L10-20`
 * links, a persisted wrap toggle and copy. Big files render plain lines in a virtualizer.
 */
export default function CodeViewer(props: ViewerProps) {
  const [loaded, setLoaded] = createSignal<Loaded | null>(null, { ownedWrite: true });
  const [failed, setFailed] = createSignal<string | null>(null, { ownedWrite: true });
  const [html, setHtml] = createSignal<{ text: string; lines: string[]; theme: string } | null>(null, { ownedWrite: true });
  const [range, setRange] = createSignal<LineRange | null>(null, { ownedWrite: true });
  const [wrap, setWrapSignal] = createSignal(loadWrap(), { ownedWrite: true });
  // Bumped to ask for a scroll to the range: on load and on hashchange.
  const [scrollReq, setScrollReq] = createSignal(0, { ownedWrite: true });
  let anchor: number | null = null;
  let scrollEl: HTMLDivElement | undefined;
  // The text an edit just saved, which the viewer already holds: the new size must not refetch it.
  let saved: { src: string; size: number } | null = null;

  const editor = createEditMode(
    props,
    (text, e) => {
      saved = { src: props.src, size: e.size };
      setLoaded({ src: props.src, text, truncated: false });
    },
    {
      topLine: () => editorLine(lines(), firstVisibleLine(scrollEl, '.cl[data-line]')),
      lang: () => (plain() ? null : lang()),
      // The editor wraps like the viewer's switch; text files always wrap there, as before.
      wrap: () => props.entry.kind !== 'code' || wrap(),
      seed: () => {
        const h = html();
        return h && h.text === current()?.text ? h : null;
      },
    },
  );

  const current = () => {
    const l = loaded();
    return l && l.src === props.src ? l : null;
  };
  const lines = createMemo(() => {
    const l = current();
    return l ? splitLines(l.text) : [];
  });
  const lang = () => (props.entry.kind === 'text' ? null : langFor(props.entry.name));
  const plain = () => {
    const l = current();
    return !!l && (l.text.length > PLAIN_BYTES || props.entry.size > PLAIN_BYTES || lines().length > PLAIN_LINES);
  };

  const readHash = () => {
    const r = parseLineHash(location.hash);
    setRange(r);
    anchor = r?.start ?? null;
    setScrollReq((n) => n + 1);
  };

  createEffect(
    () => ({ src: props.src, size: props.entry.size }),
    ({ src, size }) => {
      const known = saved;
      saved = null;
      if (known && known.src === src && known.size === size && untrack(loaded)?.src === src) return;
      const ctrl = new AbortController();
      setFailed(null);
      loadText(src, size, ctrl.signal).then(
        (r) => {
          if (ctrl.signal.aborted) return;
          setLoaded({ src, ...r });
          readHash();
        },
        (e) => {
          if (isAbort(e) || ctrl.signal.aborted) return;
          setFailed(src);
        },
      );
      return () => ctrl.abort();
    },
  );

  window.addEventListener('hashchange', readHash);
  onCleanup(() => window.removeEventListener('hashchange', readHash));

  // Highlight, and again whenever the theme changes. Plain files and text kinds skip it, and so does a viewer
  // hidden behind the editor: a save would otherwise start a whole-file pass (seconds on 1 MiB) under the
  // user's typing. It runs when editing ends.
  createEffect(
    () => {
      const l = current();
      return { text: l && !plain() && !editor.editing() ? l.text : null, lang: lang(), theme: resolvedTheme() };
    },
    ({ text, lang, theme }) => {
      if (text == null || !lang) return;
      // Back from an edit that changed nothing: what is shown is still right.
      const shown = untrack(html);
      if (shown && shown.text === text && shown.theme === theme) return;
      let stale = false;
      highlight(text, lang, theme).then(
        (out) => {
          if (stale) return;
          const ls = splitLines(out);
          // A grammar that splits lines differently from the source is ignored.
          if (ls.length === splitLines(text).length) setHtml({ text, lines: ls, theme });
        },
        () => {},
      );
      return () => {
        stale = true;
      };
    },
  );

  const rows = createMemo(() => {
    const l = current();
    const h = html();
    if (l && h && h.text === l.text) return h.lines;
    return lines().map(escapeHtml);
  });

  let plainApi: PlainApi | undefined;

  createEffect(
    () => ({ req: scrollReq(), n: lines().length, p: plain() }),
    ({ req, n, p }) => {
      if (!req || !n) return;
      const r = untrack(range);
      if (!r) return;
      const i = Math.min(r.start, n) - 1;
      if (p) {
        plainApi?.scrollTo(i);
      } else {
        const el = scrollEl?.querySelector(`[data-line="${i + 1}"]`);
        el?.scrollIntoView?.({ block: 'center' });
      }
      // One scroll per request: a click that changes the range doesn't scroll.
      setScrollReq(0);
    },
  );

  const inRange = (n: number) => {
    const r = range();
    return !!r && n >= r.start && n <= r.end;
  };

  const onGutter = (e: MouseEvent) => {
    const t = (e.target as HTMLElement).closest<HTMLElement>('.ln');
    const n = Number(t?.dataset.n);
    if (!t || !n) return;
    e.preventDefault();
    const r = clickRange(n, e.shiftKey, anchor);
    if (!e.shiftKey || anchor == null) anchor = n;
    setRange(r);
    writeLineHash(r);
  };

  const setWrap = (on: boolean) => {
    setWrapSignal(on);
    saveWrap(on);
  };

  const copyFile = async () => {
    const l = current();
    if (!l) return;
    toast((await copyText(l.text)) ? 'Copied the file' : "Couldn't copy", {
      kind: 'info',
    });
  };
  const copyLink = async () => {
    toast((await copyText(location.href)) ? 'Copied the link' : "Couldn't copy");
  };

  const gutter = () => gutterWidth(lines().length);
  const meta = () => {
    const n = lines().length;
    return `${n.toLocaleString()} ${n === 1 ? 'line' : 'lines'} · ${formatSize(props.entry.size)}`;
  };

  return (
    <Show
      when={failed() !== props.src}
      fallback={<Fallback {...props} reason={`Couldn't load ${props.entry.name}`} detail="Try again, or download the file." />}
    >
      {editor.body()}
      <div class={{ cv: true, wrap: wrap() }} data-viewer="code" style={{ '--gw': gutter() }} hidden={editor.editing()}>
        <div class="dtool">
          <span class="chip">{langLabel(lang())}</span>
          <Show when={current()}>
            <span class="meta">{meta()}</span>
          </Show>
          <span class="sp" />
          <button class="sw" role="switch" aria-checked={wrap() ? 'true' : 'false'} data-action="wrap" onClick={() => setWrap(!wrap())}>
            <i />
            <span>Wrap</span>
          </button>
          {editor.button()}
          <button class="ibtn lbl" aria-label="Copy file" data-action="copy" disabled={!current()} onClick={copyFile}>
            <Icon name="copy" />
            <span class="hide-sm">Copy</span>
          </button>
        </div>
        <Show when={range()}>
          {(r) => (
            <div class="rangebar" data-range>
              <span>
                {r().start === r().end ? 'Line ' : 'Lines '}
                <b>{r().start === r().end ? r().start : `${r().start}–${r().end}`}</b> selected
              </span>
              <span class="sp" />
              <button class="btn" onClick={copyLink}>
                Copy link to lines
              </button>
            </div>
          )}
        </Show>
        <Show when={current()?.truncated}>
          <div class="note" data-truncated>
            <Icon name="alert" />
            <span>
              Showing the first {formatSize(MAX_BYTES)} of {formatSize(props.entry.size)}.{' '}
              <a href={props.src} download={props.entry.name}>
                Download
              </a>{' '}
              the file to see all of it.
            </span>
          </div>
        </Show>
        <div
          class={{ code: true, virt: plain() }}
          role="region"
          aria-label={props.entry.kind === 'text' ? 'Text' : 'Source code'}
          ref={(el) => (scrollEl = el)}
          onClick={onGutter}
          data-plain={plain() ? '' : undefined}
        >
          <Show
            when={plain() && lines()}
            keyed
            fallback={
              <For each={rows()}>
                {(h, i) => (
                  <div class={{ cl: true, hi: inRange(i() + 1) }} data-line={i() + 1}>
                    <Row n={i() + 1} html={h} />
                  </div>
                )}
              </For>
            }
          >
            {(ls: string[]) => (
              <PlainLines
                lines={ls}
                scrollEl={() => scrollEl}
                inRange={inRange}
                bind={(api) => (plainApi = api)}
              />
            )}
          </Show>
        </div>
      </div>
    </Show>
  );
}
