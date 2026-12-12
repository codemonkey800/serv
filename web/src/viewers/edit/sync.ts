// Small helpers for the highlighted layer drawn under the editor's <textarea>.

/** The code viewer's gutter width for `count` lines: wide enough for the digits, never under 64px. */
export function gutterWidth(count: number): string {
  return `max(64px, calc(${String(Math.max(1, count)).length}ch + 28px))`;
}

/**
 * Moves the layer's rows with the field. A transform never clamps, so the two cannot drift apart at
 * either end of the scroll range.
 */
export function syncScroll(field: HTMLTextAreaElement, rows: HTMLElement): void {
  rows.style.transform = `translate(${-field.scrollLeft}px, ${-field.scrollTop}px)`;
}

/** The width the field's vertical scrollbar takes, so the layer's text column can be as wide as the field's. */
export function scrollbarWidth(field: HTMLElement): number {
  return Math.max(0, field.offsetWidth - field.clientWidth);
}
