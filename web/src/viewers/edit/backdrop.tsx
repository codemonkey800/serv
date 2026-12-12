// The highlighted copy of the editor's text: one row per line, each a line number and its coloured
// text. It sits under the transparent <textarea>, is never interactive, and follows the field's scroll.
import { For } from '@solidjs/web';

export interface BackdropProps {
  /** One HTML string per line: Shiki's token spans, or escaped text. */
  html: string[];
  /** Receives the element to move when the field scrolls (see `syncScroll`). */
  ref: (rows: HTMLElement) => void;
}

export default function Backdrop(props: BackdropProps) {
  return (
    <div class="hl" aria-hidden="true">
      <div class="rows" ref={props.ref}>
        <For each={props.html}>
          {(h) => (
            <div class="cl">
              <span class="ln" />
              <pre innerHTML={h} />
            </div>
          )}
        </For>
      </div>
    </div>
  );
}
