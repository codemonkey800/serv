// Turns one guide in docs/ into the HTML of its page on the site. The same Markdown also has to
// read well on GitHub, so nothing here needs syntax GitHub doesn't know.
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import MarkdownIt from 'markdown-it';
import anchor from 'markdown-it-anchor';
import mermaid from 'mermaid';

const REPO_URL = 'https://github.com/codemonkey800/serv';
const HEAVY_BYTES = 250_000;
const NARROW_CODE = 24;
const SHELL_LANGUAGES = new Set(['sh', 'bash', 'powershell']);
const REDUCED_MOTION = '(prefers-reduced-motion: no-preference)';
const COPY_BUTTON =
  '<button type="button" class="copy ghost icononly" hidden>' +
  '<svg class="ic" aria-hidden="true"><use href="#i-copy"/></svg><span>Copy</span></button>';

// The raw HTML a guide may hold, with the attributes each tag may carry.
const RAW_TAGS = {
  p: ['align'],
  a: ['id'],
  img: ['src', 'alt', 'width'],
  picture: [],
  source: ['srcset', 'type', 'media'],
};

mermaid.initialize({
  fontFamily: 'Geist, system-ui, sans-serif',
  // Widths of the font the site ships. Without them Mermaid silently measures another font.
  fontTables: [
    JSON.parse(readFileSync(path.join(import.meta.dirname, 'geist-font-table.json'), 'utf8')),
  ],
  deterministic: true,
  flowchart: { nodeSpacing: 20, rankSpacing: 30 },
});

/** Everything wrong with a guide. `errors` holds one `docs/<name>.md:<line>: …` line each. */
export class DocsError extends Error {
  constructor(errors) {
    super(errors.join('\n'));
    this.name = 'DocsError';
    this.errors = errors;
  }
}

/** GitHub's heading slug. A copy of the one in web/src/viewers/markdown/render.ts. */
export function slugify(text) {
  return text
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, '')
    .replace(/ /g, '-');
}

/** The pixel size of a PNG, JPEG or WebP, read from its header. */
export function imageSize(buffer) {
  const size = pngSize(buffer) ?? jpegSize(buffer) ?? webpSize(buffer);
  if (!size) throw new Error('not a PNG, JPEG or WebP image');
  return size;
}

function pngSize(buffer) {
  if (buffer.length < 24 || buffer.toString('latin1', 0, 8) !== '\x89PNG\r\n\x1a\n') return null;
  return { width: buffer.readUInt32BE(16), height: buffer.readUInt32BE(20) };
}

// Walks the segments up to the frame header, which is any SOF marker.
function jpegSize(buffer) {
  if (buffer[0] !== 0xff || buffer[1] !== 0xd8) return null;
  let at = 2;
  while (at + 9 <= buffer.length && buffer[at] === 0xff) {
    const marker = buffer[at + 1];
    if (marker === 0xff) at += 1;
    else if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd9)) at += 2;
    else if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
      return { width: buffer.readUInt16BE(at + 7), height: buffer.readUInt16BE(at + 5) };
    } else at += 2 + buffer.readUInt16BE(at + 2);
  }
  return null;
}

function webpKind(buffer) {
  if (buffer.length < 30) return null;
  if (buffer.toString('latin1', 0, 4) !== 'RIFF') return null;
  if (buffer.toString('latin1', 8, 12) !== 'WEBP') return null;
  return buffer.toString('latin1', 12, 16);
}

function webpSize(buffer) {
  switch (webpKind(buffer)) {
    case 'VP8 ':
      return { width: buffer.readUInt16LE(26) & 0x3fff, height: buffer.readUInt16LE(28) & 0x3fff };
    case 'VP8L': {
      const bits = buffer.readUInt32LE(21);
      return { width: (bits & 0x3fff) + 1, height: ((bits >>> 14) & 0x3fff) + 1 };
    }
    case 'VP8X':
      return { width: buffer.readUIntLE(24, 3) + 1, height: buffer.readUIntLE(27, 3) + 1 };
    default:
      return null;
  }
}

const isAnimatedWebp = (buffer) => webpKind(buffer) === 'VP8X' && (buffer[20] & 0x02) !== 0;

// `@` is legal in a path, and packaging/systemd/serv@.service reads better with it.
const encodePath = (file) =>
  file.split('/').map(encodeURIComponent).join('/').replaceAll('%40', '@');

function safeDecode(text) {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

/** Where a relative link or image points, as a path from the repository root. */
function repoPath(relative) {
  const target = path.posix.normalize(path.posix.join('docs', relative));
  if (relative.startsWith('/') || target === '..' || target.startsWith('../')) {
    throw new Error(`"${relative}" leaves the repository; use a path relative to docs/`);
  }
  return target;
}

/** A guide's link as the site needs it. */
function siteLink(href, { name, guides, media }) {
  if (href.startsWith('#')) return href;
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(href)?.[1];
  if (scheme || href.startsWith('//')) {
    if (scheme?.toLowerCase() === 'https') return href;
    throw new Error(`"${href}": only https: links are allowed. Write the address as code`);
  }
  const [, file, fragment] = /^([^#]*)(#.*)?$/.exec(href);
  if (!file) throw new Error(`"${href}" links to no file`);
  const target = repoPath(safeDecode(file));
  const image = /^docs\/images\/(.+)$/.exec(target)?.[1];
  if (image) {
    media.add(image);
    return `../../media/${encodePath(image)}${fragment ?? ''}`;
  }
  const guide = /^docs\/([^/]+)\.md$/.exec(target)?.[1];
  if (guide && guides.has(guide)) {
    if (guide !== name) return `../${guide}/${fragment ?? ''}`;
    return fragment ?? `../${guide}/`;
  }
  const blob = target === '.' ? REPO_URL : `${REPO_URL}/blob/main/${encodePath(target)}`;
  return `${blob}${fragment ?? ''}`;
}

/** Reads `docs/images/<file>` for an image's `src` or `srcset`, and lists it as media. */
function readImage(url, { imagesDir, media }) {
  const target = repoPath(safeDecode(url));
  const file = /^docs\/images\/(.+)$/.exec(target)?.[1];
  if (!file) throw new Error(`image "${url}" must be images/<file>`);
  let buffer;
  try {
    buffer = readFileSync(path.join(imagesDir, file));
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    throw new Error(`image "${url}" is missing from docs/images`);
  }
  let size;
  try {
    size = imageSize(buffer);
  } catch (error) {
    throw new Error(`image "${url}" is ${error.message}`);
  }
  media.add(file);

  // A lighter copy, `<stem>-1280.webp`, goes in the srcset when it exists. A clip has none: a
  // file of that name is the copy of a still with the same stem, and would be shown instead.
  const animated = isAnimatedWebp(buffer);
  const stem = file.slice(0, file.length - path.posix.extname(file).length);
  const lighter = `${stem}-1280.webp`;
  const small = !animated && existsSync(path.join(imagesDir, lighter)) ? lighter : null;
  if (!small && !animated && buffer.length > HEAVY_BYTES) {
    throw new Error(
      `image "${url}" is over 250 kB and has no lighter copy. Make one: ` +
        `ffmpeg -y -i docs/images/${file} -vf scale=1280:-2:flags=lanczos ` +
        `-c:v libwebp -quality 82 -compression_level 6 docs/images/${lighter}`,
    );
  }
  if (small) media.add(small);
  const src = `../../media/${encodePath(file)}`;
  const srcset = small && `../../media/${encodePath(small)} 1280w, ${src} ${size.width}w`;
  return { ...size, src, srcset, animated };
}

// Renders attributes in order, leaving out the ones with no value.
function tag(name, attributes, escape) {
  const pairs = Object.entries(attributes)
    .filter(([, value]) => value !== undefined && value !== null && value !== false)
    .map(([key, value]) => ` ${key}="${escape(String(value))}"`);
  return `<${name}${pairs.join('')}>`;
}

const sizes = (width) => (width ? `${width}px` : '(min-width: 1081px) 760px, 100vw');

function imageTag({ url, alt, title, width }, context) {
  if (width !== undefined && !/^[1-9]\d*$/.test(width)) {
    throw new Error(`image "${url}" has width="${width}"; use a number of pixels`);
  }
  const image = readImage(url, context);
  const shown = width ? Number(width) : image.width;
  return tag(
    'img',
    {
      class: 'shot',
      src: image.src,
      srcset: image.srcset,
      sizes: image.srcset && sizes(width),
      alt,
      title,
      width: shown,
      height: Math.round((image.height * shown) / image.width),
      loading: 'lazy',
      decoding: 'async',
    },
    context.escape,
  );
}

// An animated clip is offered only when motion is allowed; the <img> beside it is the still.
function sourceTag({ srcset, type, media }, context) {
  if (!srcset || /[\s,]/.test(srcset.trim())) {
    throw new Error('<source> takes one image: srcset="images/<file>"');
  }
  const image = readImage(srcset.trim(), context);
  return tag(
    'source',
    {
      type,
      srcset: image.srcset ?? image.src,
      sizes: image.srcset && sizes(),
      media: image.animated ? [media, REDUCED_MOTION].filter(Boolean).join(' and ') : media,
    },
    context.escape,
  );
}

/** Checks every tag of a piece of raw HTML and rewrites its images. */
function rawHtml(html, line, context) {
  const start = /<(?=[a-z/!?])/gi;
  const whole =
    /<(\/?)([a-z][^\s/>]*)((?:\s+[^\s"'<>/=]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'<>=`]+))?)*)\s*\/?>/iy;
  const attribute = /([^\s"'<>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'<>=`]+)))?/g;
  let output = '';
  let copied = 0;
  let found;
  while ((found = start.exec(html))) {
    const at = line + (html.slice(0, found.index).match(/\n/g)?.length ?? 0);
    whole.lastIndex = found.index;
    const match = whole.exec(html);
    const name = match?.[2].toLowerCase();
    if (!match || !Object.hasOwn(RAW_TAGS, name)) {
      const shown = match ? `<${match[1]}${match[2]}>` : html.slice(found.index).split('\n')[0];
      context.fail(
        at,
        `raw HTML "${shown}" is not allowed. Only <p align="center">, <img>, <picture>, ` +
          '<source> and <a id> are; write other text as code',
      );
      continue;
    }
    start.lastIndex = whole.lastIndex;
    if (match[1]) continue;

    const attributes = {};
    for (const [, key, double, single, bare] of match[3].matchAll(attribute)) {
      attributes[key.toLowerCase()] = context.unescape(double ?? single ?? bare ?? '');
    }
    const extra = Object.keys(attributes).find((key) => !RAW_TAGS[name].includes(key));
    const wrongAlign = name === 'p' && attributes.align !== 'center';
    if (extra || wrongAlign || (name === 'a' && !attributes.id)) {
      const allowed = { p: '<p align="center">', a: '<a id="…">' }[name];
      context.fail(
        at,
        allowed
          ? `only ${allowed} is allowed, not ${match[0]}`
          : `<${name}> can't carry "${extra}"`,
      );
      continue;
    }
    if (name !== 'img' && name !== 'source') continue;

    context.attempt(at, () => {
      if (name === 'img' && (!attributes.src || attributes.alt === undefined)) {
        throw new Error('<img> needs src and alt');
      }
      const rewritten =
        name === 'img'
          ? imageTag({ ...attributes, url: attributes.src }, context)
          : sourceTag(attributes, context);
      output += html.slice(copied, found.index) + rewritten;
      copied = whole.lastIndex;
    });
  }
  return output + html.slice(copied);
}

/** Reports a missing, repeated or late `#` heading, and returns its text. */
function title(tokens, context) {
  const headings = tokens.flatMap((token, i) =>
    token.type === 'heading_open' && token.tag === 'h1' ? [i] : [],
  );
  if (headings.length === 0) context.fail(1, 'no "#" heading');
  else if (headings[0] !== 0) context.fail(1, 'the "#" heading must come first');
  for (const i of headings.slice(1)) context.fail(tokens[i].map[0] + 1, 'a second "#" heading');
  if (headings.length === 0) return '';
  return tokens[headings[0] + 1].children
    .filter((child) => child.type === 'text' || child.type === 'code_inline')
    .map((child) => child.content)
    .join('');
}

// The site builds its own contents list, so the hand-written one would repeat it.
function dropContents(tokens, context) {
  for (let i = 0; i < tokens.length; i++) {
    const open = tokens[i];
    if (open.type !== 'heading_open' || open.tag !== 'h2') continue;
    if (tokens[i + 1].content !== 'Contents') continue;
    const list = tokens[i + 3];
    if (!['bullet_list_open', 'ordered_list_open'].includes(list?.type)) {
      context.fail(open.map[0] + 1, 'a "Contents" heading must be followed by its list');
      continue;
    }
    const closing = list.type.replace('open', 'close');
    let end = i + 4;
    while (tokens[end].type !== closing || tokens[end].level !== list.level) end++;
    tokens.splice(i, end - i + 1);
    i--;
  }
}

// GitHub's `> [!NOTE]` blockquotes, which markdown-it reads as plain ones.
function alerts(tokens) {
  for (let i = 0; i < tokens.length; i++) {
    const open = tokens[i];
    if (open.type !== 'blockquote_open' || tokens[i + 1]?.type !== 'paragraph_open') continue;
    const children = tokens[i + 2].children;
    const kind = /^\[!(note|tip|important|warning|caution)\]\s*$/i.exec(children[0]?.content)?.[1];
    if (!kind || children[0].type !== 'text') continue;
    if (children[1] && !['softbreak', 'hardbreak'].includes(children[1].type)) continue;

    let end = i + 1;
    while (tokens[end].type !== 'blockquote_close' || tokens[end].level !== open.level) end++;
    open.meta = { alert: kind[0].toUpperCase() + kind.slice(1).toLowerCase() };
    tokens[end].meta = open.meta;
    children.splice(0, 2);
    // The marker may be a paragraph of its own.
    if (children.length === 0) tokens.splice(i + 1, 3);
  }
}

/** Rewrites links, images and raw HTML, with the line each one is on. */
function rewrite(tokens, context) {
  let line = 1;
  for (const token of tokens) {
    // Table cells have no line of their own, so they keep their row's.
    if (token.map) line = token.map[0] + 1;
    if (token.type === 'html_block') token.content = rawHtml(token.content, line, context);
    if (token.type !== 'inline') continue;
    let at = line;
    for (const child of token.children) {
      if (child.type === 'softbreak' || child.type === 'hardbreak') at++;
      if (child.type === 'html_inline') child.content = rawHtml(child.content, at, context);
      if (child.type === 'link_open') {
        context.attempt(at, () => {
          child.attrSet('href', siteLink(child.attrGet('href'), context));
        });
      }
      if (child.type === 'image') {
        context.attempt(at, () => {
          const html = imageTag(
            {
              url: child.attrGet('src'),
              alt: context.textOf(child.children),
              title: child.attrGet('title'),
            },
            context,
          );
          child.type = 'html_inline';
          child.content = html;
        });
      }
    }
  }
}

function tableLabel(tokens, start) {
  const cells = [];
  for (let i = start; tokens[i].type !== 'thead_close'; i++) {
    if (tokens[i].type !== 'inline') continue;
    const text = tokens[i].children
      .filter((child) => child.type === 'text' || child.type === 'code_inline')
      .map((child) => child.content)
      .join('');
    if (text) cells.push(text);
  }
  return cells.length ? `Table: ${cells.join(', ')}` : 'Table';
}

// The options the web UI converts with. Every link is let through so that siteLink can refuse it
// with a line number, where markdown-it would quietly print it as text.
function parser() {
  const md = new MarkdownIt({ html: true, linkify: false, typographer: false });
  md.validateLink = () => true;

  // Added before the anchor plugin, so it sees only what the guide itself wrote.
  md.core.ruler.push('site', (state) => {
    const context = state.env.context;
    state.env.h1 = title(state.tokens, context);
    dropContents(state.tokens, context);
    alerts(state.tokens);
    rewrite(state.tokens, context);
  });

  const permalink = anchor.permalink.linkAfterHeader({
    class: 'anchor',
    style: 'visually-hidden',
    visuallyHiddenClass: 'vh',
    symbol: '#',
    assistiveText: (heading) => `Link to “${heading}”`,
    wrapper: ['<div class="hd">', '</div>'],
  });
  md.use(anchor, {
    slugify,
    tabIndex: false,
    permalink: (slug, options, state, i) => {
      if (state.tokens[i].tag !== 'h1') permalink(slug, options, state, i);
    },
  });

  const { escapeHtml } = md.utils;
  const rules = md.renderer.rules;
  const code = (token) =>
    `<pre tabindex="0"><code>${escapeHtml(token.content.trimEnd())}</code></pre>`;
  rules.code_block = (tokens, i) => `<div class="block">${code(tokens[i])}</div>\n`;
  rules.fence = (tokens, i) => {
    const language = tokens[i].info.trim().split(/\s+/)[0];
    const button = SHELL_LANGUAGES.has(language) ? COPY_BUTTON : '';
    return `<div class="block">${code(tokens[i])}${button}</div>\n`;
  };
  rules.code_inline = (tokens, i) => {
    const { content } = tokens[i];
    // A short flag or name stays on one line instead of breaking at its hyphens.
    const narrow = content.length <= NARROW_CODE ? ' class="nb"' : '';
    return `<code${narrow}>${escapeHtml(content)}</code>`;
  };
  rules.blockquote_open = (tokens, i) => {
    const kind = tokens[i].meta?.alert;
    return kind
      ? `<div class="note" role="note"><p class="note-title">${kind}</p>\n`
      : '<blockquote>\n';
  };
  rules.blockquote_close = (tokens, i) => (tokens[i].meta?.alert ? '</div>\n' : '</blockquote>\n');
  rules.table_open = (tokens, i) =>
    `<div class="tbl" role="region" tabindex="0" aria-label="${escapeHtml(tableLabel(tokens, i))}">` +
    '<table>\n';
  rules.table_close = () => '</table></div>\n';
  return md;
}

const md = parser();

/** One Mermaid fence as an inline SVG, or the reason it can't be one. */
async function diagram(token, id, number, context) {
  // The fence's own line; the diagram's first line is the one after.
  const line = token.map[0] + 1;
  const fail = (message, at = line) => context.fail(at, `diagram ${number}: ${message}`);

  const source = token.content;
  const foreign = /[^\x00-\x7f]/u.exec(source);
  if (foreign) {
    const code = foreign[0].codePointAt(0).toString(16).toUpperCase().padStart(4, '0');
    const at = line + source.slice(0, foreign.index).split('\n').length;
    return fail(`"${foreign[0]}" (U+${code}) is not ASCII, so it can't be measured`, at);
  }

  let result;
  try {
    result = await mermaid.render(id, source);
  } catch (error) {
    const message = (error.shortMessage ?? error.message).replace(/\s*\n\s*/g, ' ');
    return fail(message, line + (error.line ?? 0));
  }
  if (result.warnings.length > 0) {
    return fail(result.warnings.map((warning) => warning.message).join(' '));
  }
  const label = /<title[^>]*>([\s\S]*?)<\/title>/.exec(result.svg)?.[1];
  if (!label || !/<desc[\s>]/.test(result.svg)) return fail('needs accTitle and accDescr');

  const escaped = md.utils.escapeHtml(context.unescape(label));
  token.type = 'html_block';
  token.content =
    `<div class="diagram" role="region" tabindex="0" aria-label="Diagram, scrollable: ${escaped}" ` +
    `style="--natural:${Math.ceil(result.width)}px">${result.svg}</div>\n`;
}

/**
 * Converts the guide docs/<name>.md. `guides` names every published guide, without `.md`, and
 * `imagesDir` is docs/images.
 *
 * Returns the page's `html` (starting with its <h1>), that heading's text as `h1`, the contents
 * list as `toc` (`{ level, id, html }` for each h2 to h6), and the `media` file names the page
 * uses from docs/images. Throws a DocsError listing everything that is wrong.
 */
export async function renderGuide({ name, source, guides, imagesDir }) {
  const errors = [];
  const media = new Set();
  const context = {
    name,
    guides: new Set(guides),
    imagesDir,
    media,
    escape: md.utils.escapeHtml,
    unescape: md.utils.unescapeAll,
    textOf: (tokens) => md.renderer.renderInlineAsText(tokens, md.options, {}),
    fail: (line, message) => errors.push(`docs/${name}.md:${line}: ${message}`),
    attempt: (line, action) => {
      try {
        action();
      } catch (error) {
        context.fail(line, error.message);
      }
    },
  };
  const env = { context };
  const tokens = md.parse(source, env);

  let diagrams = 0;
  for (const token of tokens) {
    if (token.type !== 'fence' || token.info.trim().split(/\s+/)[0] !== 'mermaid') continue;
    diagrams++;
    await diagram(token, `diagram-${name}-${diagrams}`, diagrams, context);
  }
  if (errors.length > 0) throw new DocsError(errors);

  const toc = [];
  for (const [i, token] of tokens.entries()) {
    if (token.type !== 'heading_open' || token.tag === 'h1') continue;
    const inline = tokens[i + 1].children.filter(
      (child) => !['link_open', 'link_close', 'html_inline'].includes(child.type),
    );
    toc.push({
      level: Number(token.tag.slice(1)),
      id: token.attrGet('id'),
      html: md.renderer.renderInline(inline, md.options, env),
    });
  }

  return {
    html: md.renderer.render(tokens, md.options, env),
    h1: env.h1,
    toc,
    media: [...media].sort(),
  };
}
