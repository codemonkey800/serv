// Small helpers for the highlighted layer drawn under the editor's <textarea>.

/** Above this many lines, with wrap off, the layer draws only the rows in view (see `Backdrop`). */
export const WINDOW_MIN = 500;

/** The code viewer's gutter width for `count` lines: wide enough for the digits, never under 64px. */
export function gutterWidth(count: number): string {
  return `max(64px, calc(${String(Math.max(1, count)).length}ch + 28px))`;
}

/**
 * Moves the layer's rows with the field. A transform never clamps, so the two cannot drift apart at
 * either end of the scroll range. `top` is where the first drawn row starts when the layer holds only a window.
 */
export function syncScroll(field: HTMLTextAreaElement, rows: HTMLElement, top = 0): void {
  rows.style.transform = `translate(${-field.scrollLeft}px, ${top - field.scrollTop}px)`;
}

/** The width the field's vertical scrollbar takes, so the layer's text column can be as wide as the field's. */
export function scrollbarWidth(field: HTMLElement): number {
  return Math.max(0, field.offsetWidth - field.clientWidth);
}

const PROBE_FEW = 2_000;
const PROBE_MANY = 22_000;

/**
 * The height one line takes in `field`, as the browser lays it out: the difference between two hidden
 * textareas of the same font that hold 2,000 and 22,000 empty lines, so the field's padding cancels out.
 * Not `line-height` times the line number: a browser rounds the line box (to 1/64px or to a pixel), and over
 * 19,000 lines that is dozens of pixels. 0 where there is no layout (jsdom).
 */
export function measurePitch(field: HTMLElement): number {
  const cs = getComputedStyle(field);
  const probe = document.createElement('textarea');
  probe.setAttribute('wrap', 'off');
  probe.setAttribute('aria-hidden', 'true');
  probe.tabIndex = -1;
  probe.readOnly = true;
  Object.assign(probe.style, {
    position: 'fixed',
    left: '-9999px',
    top: '0',
    width: '120px',
    height: '60px',
    padding: '0',
    border: '0',
    overflow: 'scroll',
    visibility: 'hidden',
    whiteSpace: 'pre',
    fontFamily: cs.fontFamily,
    fontSize: cs.fontSize,
    fontWeight: cs.fontWeight,
    fontStyle: cs.fontStyle,
    letterSpacing: cs.letterSpacing,
    lineHeight: cs.lineHeight,
  });
  document.body.append(probe);
  try {
    probe.value = '\n'.repeat(PROBE_FEW - 1);
    const few = probe.scrollHeight;
    probe.value = '\n'.repeat(PROBE_MANY - 1);
    const many = probe.scrollHeight;
    const pitch = (many - few) / (PROBE_MANY - PROBE_FEW);
    return Number.isFinite(pitch) && pitch > 0 ? pitch : 0;
  } finally {
    probe.remove();
  }
}

let paddingBottomCounts: boolean | null = null;

/** Whether `scrollHeight` of a textarea includes its bottom padding (Chrome does; engines have differed). */
function scrollHeightHasPaddingBottom(): boolean {
  if (paddingBottomCounts !== null) return paddingBottomCounts;
  const probe = document.createElement('textarea');
  probe.setAttribute('wrap', 'off');
  Object.assign(probe.style, {
    position: 'fixed',
    left: '-9999px',
    width: '60px',
    height: '30px',
    padding: '0',
    border: '0',
    overflow: 'scroll',
    visibility: 'hidden',
    fontSize: '10px',
    lineHeight: '10px',
  });
  probe.value = '\n'.repeat(20);
  document.body.append(probe);
  const bare = probe.scrollHeight;
  probe.style.paddingBottom = '40px';
  paddingBottomCounts = probe.scrollHeight - bare >= 39;
  probe.remove();
  return paddingBottomCounts;
}

/**
 * The height of one visual line in `field` as the field itself has it: its content height over `lines`, the number
 * of visual lines it holds. `approx` (from `measurePitch`) is only a sanity bound. A browser rounds each line box
 * (to 1/64px here), and a probe built from the same font does not always round the same way: 16px at 1.7 is 27.2
 * in the probe and 27.1875 in the field, which is 300px over 19,000 lines. 0 when the field cannot say.
 */
export function fieldPitch(field: HTMLElement, lines: number, approx: number): number {
  if (lines <= 0) return 0;
  const cs = getComputedStyle(field);
  const content = field.scrollHeight - (parseFloat(cs.paddingTop) || 0) - (scrollHeightHasPaddingBottom() ? parseFloat(cs.paddingBottom) || 0 : 0);
  const pitch = content / lines;
  return Number.isFinite(pitch) && Math.abs(pitch - approx) <= approx * 0.05 ? pitch : 0;
}

export interface RowWindow {
  start: number;
  end: number;
}

/**
 * The rows to draw when the view shows lines `first` to `last` (exclusive) of `count`: those and as many again
 * above and below. `current` is kept while the view is still well inside it, so a slow scroll does not rewrite
 * the rows on every step.
 */
export function rowWindow(first: number, last: number, count: number, current: RowWindow | null): RowWindow {
  first = Math.max(0, Math.min(count, first));
  last = Math.max(first, Math.min(count, last));
  const over = Math.max(30, last - first);
  const margin = Math.ceil(over / 2);
  if (current && current.end <= count && (current.start === 0 || current.start <= first - margin) && (current.end === count || current.end >= last + margin)) {
    return current;
  }
  return { start: Math.max(0, first - over), end: Math.min(count, last + over) };
}
