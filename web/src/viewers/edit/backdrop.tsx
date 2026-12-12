// The highlighted copy of the editor's text: one row per line, each a line number and its coloured
// text. It sits under the transparent <textarea>, is never interactive, and follows the field's scroll.
import { createEffect, untrack } from 'solid-js';

export interface BackdropProps {
  /** One HTML string per line: Shiki's token spans, or escaped text. */
  html: string[];
  /** Receives the element to move when the field scrolls (see `syncScroll`). */
  ref: (rows: HTMLElement) => void;
}

function makeRow(html: string): HTMLElement {
  const row = document.createElement('div');
  row.className = 'cl';
  const ln = document.createElement('span');
  ln.className = 'ln';
  const pre = document.createElement('pre');
  pre.innerHTML = html;
  row.append(ln, pre);
  return row;
}

/**
 * The rows are kept by hand, not by a keyed list: a changed line rewrites the text of its own row in place.
 * Replacing the row instead would renumber the CSS counter of every row below it, which costs a relayout of
 * the whole gutter on each keystroke in a big file. Only an added or removed line changes the row list.
 */
export default function Backdrop(props: BackdropProps) {
  let rows!: HTMLElement;
  let shown: string[] = [];

  const apply = (next: string[]) => {
    const old = shown;
    shown = next;
    const min = Math.min(old.length, next.length);
    let head = 0;
    while (head < min && old[head] === next[head]) head++;
    let tail = 0;
    while (tail < min - head && old[old.length - 1 - tail] === next[next.length - 1 - tail]) tail++;
    const oldEnd = old.length - tail;
    const newEnd = next.length - tail;
    const common = Math.min(oldEnd - head, newEnd - head);
    const kids = rows.children;
    for (let i = head; i < head + common; i++) (kids[i]!.lastElementChild as HTMLElement).innerHTML = next[i]!;
    if (oldEnd - head > common) {
      const gone = Array.from({ length: oldEnd - head - common }, (_, i) => kids[head + common + i]!);
      for (const row of gone) row.remove();
    } else if (newEnd - head > common) {
      const before = kids[head + common] ?? null;
      const add = document.createDocumentFragment();
      for (let i = head + common; i < newEnd; i++) add.append(makeRow(next[i]!));
      rows.insertBefore(add, before);
    }
  };

  createEffect(() => props.html, apply);

  return (
    <div class="hl" aria-hidden="true">
      <div
        class="rows"
        ref={(el: HTMLElement) => {
          rows = el;
          apply(untrack(() => props.html));
          props.ref(el);
        }}
      />
    </div>
  );
}
