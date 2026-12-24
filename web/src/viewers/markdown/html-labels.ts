import { isServMediaUrl } from './render';

type HtmlLabels = (typeof import('@mermaid-js/plugin-html-labels'))['htmlLabels'];

// The tags the plugin keeps as written (its own pattern). The rest of a label reaches the page
// escaped, and the elements it makes from Markdown have no attributes.
const TAG = /<\/?[a-zA-Z][\w-]*(?:\s[^<>]*)?\/?>/g;
// The rest of a tag whose every quote closes inside it, so the HTML parser reads nothing past its `>`.
const TAG_END = /(?:[\t\n\f\r ]+[^\t\n\f\r "'<>/=]+(?:[\t\n\f\r ]*=[\t\n\f\r ]*(?:"[^"<>]*"|'[^'<>]*'|[^\t\n\f\r "'<>=`]+))?)*[\t\n\f\r ]*\/?>/
  .source;
const CLOSED_TAG = new RegExp(`^<\\/?[a-zA-Z][\\w-]*${TAG_END}$`);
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

// The tags the plugin keeps that Mermaid's own labels don't draw, which leaves out `<br>`, `<a>`,
// `<img>` and the bold, italic, underline, strike, sub and sup ones. These break lines:
const BLOCK =
  'address|article|blockquote|caption|center|dd|dir|div|dl|dt|figcaption|figure|h[1-6]|hgroup|hr|li|menu|ol|p|pre|section|table|tbody|td|tfoot|th|thead|tr|ul';
const UNDRAWN = `${BLOCK}|abbr|acronym|bdi|bdo|big|cite|code|col|colgroup|data|dfn|font|kbd|mark|nobr|q|rp|rt|ruby|samp|small|span|time|tt|var|wbr`;
// Holds for a label the plugin declines for its icon or math. One with a backtick is left alone, as
// the tag may be code. It goes in a lookbehind, which reads right to left, so `^` is written last.
const DECLINED = /(?=[^`]*$)(?=[^]*?(?:fa[bdklrs]?:fa-[\w-]|\$\$[^]*?\$\$))^/.source;
const TAG_AT = `</?(?:${UNDRAWN})${TAG_END}`;
// A run of those tags in such a label. The name is checked first, so only a tag costs a look back.
const UNDRAWN_TAGS = new RegExp(`(?=</?(?:${UNDRAWN})[\\t\\n\\f\\r />])(?<=${DECLINED}[^]*)${TAG_AT}(?:${TAG_AT})*`, 'i');
const BLOCK_TAG = new RegExp(`</?(?:${BLOCK})[\\s/>]`, 'i');

/**
 * The HTML labels plugin, dropping the tags that would show as text in a label it leaves to Mermaid
 * for its icon or math. Each run of them is drawn as an empty box, or a narrow gap for one that
 * breaks a line, so that words don't run together.
 */
export function dropUndrawnTags(p: HtmlLabels): HtmlLabels {
  return {
    ...p,
    inline: [
      {
        pattern: UNDRAWN_TAGS,
        box: (tags, { font }) => ({ width: BLOCK_TAG.test(tags) ? font.size / 4 : 0, height: 0, baseline: 0, node: { tag: 'g' } }),
      },
    ],
  };
}
