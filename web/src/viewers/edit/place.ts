// Placing the caret and the scroll in the editor's <textarea>. Setting a field's value from script puts
// the caret at the end, and a plain focus() then scrolls there; this puts both where the viewer was.

/** Computed properties a mirror needs to wrap text exactly as the field does. */
const COPIED = [
  'fontFamily',
  'fontSize',
  'fontWeight',
  'fontStyle',
  'fontVariant',
  'fontStretch',
  'lineHeight',
  'letterSpacing',
  'wordSpacing',
  'textTransform',
  'textIndent',
  'tabSize',
  'wordBreak',
  'paddingTop',
  'paddingRight',
  'paddingBottom',
  'paddingLeft',
] as const;

const px = (v: string | undefined): number => {
  const n = parseFloat(v ?? '');
  return Number.isFinite(n) ? n : 0;
};

/**
 * How far the field has to scroll for the line that starts at `offset` to sit where line 1 sits at
 * scrollTop 0. Measured in a hidden copy of the field, so soft-wrapped lines count for what they take.
 */
export function topOfOffset(el: HTMLTextAreaElement, offset: number): number {
  if (offset <= 0) return 0;
  const cs = getComputedStyle(el);
  const mirror = document.createElement('div');
  const s = mirror.style;
  for (const p of COPIED) s[p] = cs[p];
  const wraps = el.getAttribute('wrap') !== 'off';
  s.position = 'absolute';
  s.top = '0';
  s.left = '0';
  s.visibility = 'hidden';
  s.pointerEvents = 'none';
  s.overflow = 'hidden';
  s.boxSizing = 'border-box';
  s.width = `${el.clientWidth}px`;
  s.whiteSpace = wraps ? 'pre-wrap' : 'pre';
  s.overflowWrap = wraps ? 'break-word' : 'normal';
  mirror.setAttribute('aria-hidden', 'true');
  const marker = document.createElement('span');
  marker.textContent = '​';
  mirror.append(document.createTextNode(el.value.slice(0, offset)), marker);
  document.body.append(mirror);
  try {
    return Math.max(0, marker.offsetTop - px(cs.paddingTop));
  } finally {
    mirror.remove();
  }
}

/**
 * Puts the caret at `offset` and the line it starts at the top of the field, without letting the
 * browser scroll to reveal the caret (that is what jumped to the end).
 */
export function placeCaret(el: HTMLTextAreaElement, offset: number): void {
  if (!el.isConnected) return;
  const top = topOfOffset(el, offset);
  el.setSelectionRange(offset, offset);
  el.focus({ preventScroll: true });
  el.scrollTop = top;
  el.scrollLeft = 0;
}
