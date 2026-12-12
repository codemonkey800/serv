// The highlighted copy of the editor's text: one row per line, each a line number and its coloured
// text. It sits under the transparent <textarea>, is never interactive, and follows the field's scroll.
//
// A browser lays out and paints every row on each change, which for a ~1 MiB file is hundreds of milliseconds per
// keystroke. So above WINDOW_MIN lines the layer draws only the rows in view, plus a screen above and below, and
// moves them to where their first line is in the field with a transform. The line numbers are attributes on the
// rows, not a CSS counter, which would renumber every row below an inserted line.
//  - Wrap off: every line is one visual line, so line i is `i * pitch` down. `pitch` is read from the field.
//  - Wrap on: a line takes as many visual lines as it wraps into, so a `LineMap` holds the count for each line,
//    measured once in a hidden box of the field's width and kept up to date as the text changes.
// Small files, and a browser with no layout (jsdom), draw every row.
import { createEffect, untrack } from 'solid-js';
import { countLines, LineMap } from './linemap';
import { fieldPitch, measurePitch, rowWindow, syncScroll, WINDOW_MIN, type RowWindow } from './sync';

export interface BackdropApi {
  /** Puts the layer where `field` is. `remeasure` when the field's size or font may have changed. */
  sync(field: HTMLTextAreaElement, remeasure?: boolean): void;
}

export interface BackdropProps {
  /** One HTML string per line: Shiki's token spans, or escaped text. */
  html: string[];
  /** The same lines as plain text, to measure how they wrap. */
  text: string[];
  /** Whether the field wraps. */
  wrap: boolean;
  /** Receives the handle to move the layer when the field scrolls or changes. */
  ref: (api: BackdropApi) => void;
}

interface Row {
  el: HTMLElement;
  ln: HTMLElement;
  pre: HTMLElement;
  /** What the row shows now, so an unchanged row is not touched. */
  html: string;
  n: number;
}

function makeRow(html = ''): Row {
  const el = document.createElement('div');
  el.className = 'cl';
  const ln = document.createElement('span');
  ln.className = 'ln';
  const pre = document.createElement('pre');
  if (html) pre.innerHTML = html;
  el.append(ln, pre);
  return { el, ln, pre, html, n: 0 };
}

type Mode = 'wait' | 'full' | 'win';

/** Past this many lines at once, measure the whole text instead of the changed range. */
const MEASURE_RANGE_MAX = 2_000;
/** How long a width change must hold still before every line is measured again. */
const REMEASURE_MS = 120;

export default function Backdrop(props: BackdropProps) {
  let hl!: HTMLElement;
  let rowsEl!: HTMLElement;
  let measurer!: HTMLElement;
  let current: string[] = untrack(() => props.html);
  let text: string[] = untrack(() => props.text);
  let wrap = untrack(() => props.wrap);
  let field: HTMLTextAreaElement | undefined;
  let rows: Row[] = [];
  /** The HTML the rows of a full list show: the base of the next diff. */
  let shown: string[] = [];
  let mode: Mode | null = null;
  let win: RowWindow = { start: 0, end: 0 };
  /** px between two lines in the field. Null: not measured for the current font. */
  let pitch: number | null = null;
  /** The pitch was only estimated from a probe: take it from the field itself once its lines are counted. */
  let refine = false;
  let pad = 0;
  let fontKey = '';
  /** The field's scroll position and height at the last sync. */
  let top = 0;
  let height = 0;
  // Wrap on: how many visual lines each line takes, and what still has to be measured.
  const map = new LineMap();
  let colWidth = 0;
  let measuredWidth = -1;
  let pendingAll = true;
  let pendFrom = Infinity;
  let pendTo = -1;
  let remeasure: ReturnType<typeof setTimeout> | undefined;

  const windowable = () => current.length > WINDOW_MIN;
  const wanted = (): Mode => {
    if (!windowable()) return 'full';
    if (pitch === null) return 'wait';
    return pitch > 0 ? 'win' : 'full';
  };

  const number = (r: Row, line: number) => {
    if (r.n === line + 1) return;
    r.ln.setAttribute('data-n', String(line + 1));
    r.n = line + 1;
  };

  /** Full list: rewrites only the rows that differ, and adds or removes rows only where lines were added or removed. */
  const applyFull = () => {
    const old = shown;
    const next = current;
    if (old === next) return;
    shown = next;
    const min = Math.min(old.length, next.length);
    let head = 0;
    while (head < min && old[head] === next[head]) head++;
    let tail = 0;
    while (tail < min - head && old[old.length - 1 - tail] === next[next.length - 1 - tail]) tail++;
    const oldEnd = old.length - tail;
    const newEnd = next.length - tail;
    const common = Math.min(oldEnd - head, newEnd - head);
    // A changed line is rewritten in place: a replaced row would be a new box in the layout of every row below.
    for (let i = head; i < head + common; i++) {
      rows[i]!.pre.innerHTML = next[i]!;
      rows[i]!.html = next[i]!;
    }
    if (oldEnd - head > common) {
      for (const r of rows.splice(head + common, oldEnd - head - common)) r.el.remove();
    } else if (newEnd - head > common) {
      const before = rows[head + common]?.el ?? null;
      const add = document.createDocumentFragment();
      const made: Row[] = [];
      for (let i = head + common; i < newEnd; i++) {
        const r = makeRow(next[i]!);
        made.push(r);
        add.append(r.el);
      }
      rowsEl.insertBefore(add, before);
      rows.splice(head + common, 0, ...made);
    }
    for (let i = head; i < next.length; i++) number(rows[i]!, i);
  };

  /** The first line to draw for `y` px down the text, and how far down the rows start. */
  const lineAtY = (y: number) => (wrap ? map.lineAt(y / pitch!) : Math.max(0, Math.floor(y / pitch!)));
  const offsetOf = (line: number) => (wrap ? map.before(line) : line) * pitch!;

  /** Only the rows in `win`, each one rewritten if it holds another line than before. */
  const applyWin = () => {
    const n = current.length;
    win = rowWindow(lineAtY(top - pad), lineAtY(top + height - pad) + 1, n, win);
    const want = win.end - win.start;
    while (rows.length > want) rows.pop()!.el.remove();
    if (rows.length < want) {
      const add = document.createDocumentFragment();
      while (rows.length < want) {
        const r = makeRow();
        rows.push(r);
        add.append(r.el);
      }
      rowsEl.append(add);
    }
    for (let i = 0; i < want; i++) {
      const r = rows[i]!;
      const line = win.start + i;
      const h = current[line] ?? '';
      if (r.html !== h) {
        r.pre.innerHTML = h;
        r.html = h;
      }
      number(r, line);
    }
  };

  const update = () => {
    let m = wanted();
    if (m === 'wait' && field) {
      pitch = measurePitch(field);
      refine = true;
      m = wanted();
    }
    if (m !== mode) {
      rowsEl.textContent = '';
      rows = [];
      shown = [];
      win = { start: 0, end: 0 };
      mode = m;
      rowsEl.classList.toggle('win', m === 'win');
    }
    rowsEl.classList.toggle('fix', m === 'win' && !wrap);
    if (m === 'full') applyFull();
    else if (m === 'win') applyWin();
  };

  /** Notes which lines have a new text, so their wrapping is measured at the next sync. */
  const noteText = (next: string[]) => {
    const old = text;
    text = next;
    if (!wrap) return;
    const min = Math.min(old.length, next.length);
    let head = 0;
    while (head < min && old[head] === next[head]) head++;
    if (head === old.length && head === next.length) return;
    let tail = 0;
    while (tail < min - head && old[old.length - 1 - tail] === next[next.length - 1 - tail]) tail++;
    map.splice(head, old.length - tail, next.length - tail);
    pendFrom = Math.min(pendFrom, head);
    pendTo = Math.max(pendTo, next.length - tail);
  };

  /** Measures every line that is not known yet, in one layout of the hidden box. */
  const measurePending = () => {
    if (!wrap || !field || !pitch) return;
    if (map.length !== text.length) {
      map.reset(text.length);
      pendingAll = true;
    }
    let from = pendFrom;
    let to = Math.min(pendTo, text.length);
    const all = pendingAll || to - from > MEASURE_RANGE_MAX;
    if (all) {
      from = 0;
      to = text.length;
    }
    pendingAll = false;
    pendFrom = Infinity;
    pendTo = -1;
    if (to <= from) return;
    // Lines inside the drawn rows are read off those rows by `readRows`, which saves a layout of the hidden box.
    if (!all && mode === 'win' && from >= win.start && to <= win.end) return;
    measuredWidth = colWidth;
    const counts = countLines(measurer, text, from, to, colWidth, pitch);
    for (let i = 0; i < counts.length; i++) map.set(from + i, counts[i]!);
  };

  /** The rows in view wrap as the field does: record what they really take, and fix the count if it was a guess. */
  const readRows = () => {
    if (!wrap || !pitch) return;
    for (let i = 0; i < rows.length; i++) {
      map.set(win.start + i, Math.max(1, Math.round(rows[i]!.el.offsetHeight / pitch)));
    }
  };

  const sync = (f: HTMLTextAreaElement, measure = false) => {
    field = f;
    if (measure || !fontKey) {
      const cs = getComputedStyle(f);
      pad = parseFloat(cs.paddingTop) || 0;
      colWidth = Math.max(0, f.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0));
      const key = `${cs.fontFamily}|${cs.fontSize}|${cs.lineHeight}`;
      if (key !== fontKey) {
        fontKey = key;
        pitch = null;
        pendingAll = true;
        refine = true;
      }
    }
    if (windowable() && pitch === null) {
      pitch = measurePitch(f);
      refine = true;
    }
    top = f.scrollTop;
    height = f.clientHeight;
    if (wrap && windowable() && pitch) {
      // A new width wraps lines differently. Keep the old counts while the field is being dragged, then redo them.
      if (measuredWidth >= 0 && Math.abs(colWidth - measuredWidth) > 0.5 && !pendingAll) {
        clearTimeout(remeasure);
        remeasure = setTimeout(() => {
          pendingAll = true;
          if (field) sync(field);
        }, REMEASURE_MS);
      } else {
        measurePending();
      }
    }
    if (refine && pitch && windowable() && (!wrap || measuredWidth >= 0)) {
      pitch = fieldPitch(f, wrap ? map.before(current.length) : current.length, pitch) || pitch;
      refine = false;
    }
    update();
    if (mode === 'win') {
      readRows();
      rowsEl.style.setProperty('--lh', `${pitch}px`);
      syncScroll(f, rowsEl, offsetOf(win.start));
    } else {
      syncScroll(f, rowsEl);
    }
    // Find-in-page can scroll an overflow:hidden box from outside. The layer must stay where the transform puts it.
    if (hl.scrollTop) hl.scrollTop = 0;
    if (hl.scrollLeft) hl.scrollLeft = 0;
  };

  createEffect(
    () => ({ html: props.html, text: props.text }),
    ({ html, text: t }) => {
      current = html;
      noteText(t);
      if (rowsEl) update();
    },
  );
  createEffect(
    () => props.wrap,
    (w) => {
      if (w === wrap) return;
      wrap = w;
      pendingAll = true;
      measuredWidth = -1;
      if (rowsEl) update();
    },
  );

  return (
    <div
      class="hl"
      aria-hidden="true"
      ref={(el: HTMLElement) => {
        hl = el;
      }}
    >
      <div class="mx" ref={(el: HTMLElement) => (measurer = el)} />
      <div
        class="rows"
        ref={(el: HTMLElement) => {
          rowsEl = el;
          update();
          props.ref({ sync });
        }}
      />
    </div>
  );
}
