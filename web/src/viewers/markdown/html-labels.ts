import { isServMediaUrl } from './render';

type HtmlLabels = (typeof import('@mermaid-js/plugin-html-labels'))['htmlLabels'];

// The tags the plugin keeps as written (its own pattern). The rest of a label reaches the page
// escaped, and the elements it makes from Markdown have no attributes.
const TAG = /<\/?[a-zA-Z][\w-]*(?:\s[^<>]*)?\/?>/g;
// A tag whose every quote closes inside it, so the HTML parser reads nothing past its `>`.
const CLOSED_TAG =
  /^<\/?[a-zA-Z][\w-]*(?:[\t\n\f\r ]+[^\t\n\f\r "'<>/=]+(?:[\t\n\f\r ]*=[\t\n\f\r ]*(?:"[^"<>]*"|'[^'<>]*'|[^\t\n\f\r "'<>=`]+))?)*[\t\n\f\r ]*\/?>$/;
// CSS that can load something: a loading function, or an escape that could spell one. The plugin
// drops such declarations, but misses a `url()` in a shorthand holding `var()`, or one spelled
// with escapes in a custom property.
const CSS_LOADS = /url\(|image-set\(|image\(|\\/i;

/**
 * True when the plugin's HTML for a label might load from a `/__serv/` route. It errs towards yes.
 * Each tag is read on its own: parsing the whole label would miss one inside a comment or a
 * `<textarea>`, which the plugin escapes, leaving the tag live.
 */
export function mayLoadServMedia(label: string): boolean {
  const t = document.createElement('template');
  return (label.match(TAG) ?? []).some((tag) => {
    if (!CLOSED_TAG.test(tag)) return true;
    // As a `<div>`, so the parser keeps the element whatever it was. A template loads nothing.
    t.innerHTML = tag.replace(/^<\/?[a-zA-Z][\w-]*/, '<div');
    const el = t.content.firstElementChild!;
    const src = el.getAttribute('src');
    return (src != null && isServMediaUrl(src)) || CSS_LOADS.test(el.getAttribute('style') ?? '');
  });
}

/**
 * The HTML labels plugin, kept off `/__serv/` routes. It loads a label's images while Mermaid
 * draws, so removing them from the drawn diagram would be too late: its preload list skips them,
 * and it declines a label that might load one, which Mermaid then draws itself.
 */
export function guardServMedia(p: HtmlLabels): HtmlLabels {
  // Both are there in the pinned version. Were one to go, a draw would throw, not load unguarded.
  const resources = p.resources!;
  const label = p.label!;
  return {
    ...p,
    resources: {
      ...resources,
      missing: (text, ctx) => resources.missing(text, ctx).filter((r) => !isServMediaUrl(r.name)),
    },
    label: { ...label, box: (raw, ...rest) => (mayLoadServMedia(raw) ? undefined : label.box(raw, ...rest)) },
  };
}
