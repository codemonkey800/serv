// Builds site/src and the guides in docs/, plus every media/<name> they reference from
// docs/images, into site/dist. Also home to the small HTML, CSS and JS scanner that check.mjs
// shares. It imports no npm package itself: the docs code is loaded only to build the guides.
import { promises as fs } from 'node:fs';
import path from 'node:path';

export const SITE_URL = 'https://codemonkey800.github.io/serv/';
export const SITE_PATH = '/serv/';

const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: '\u00a0' };
const RAW_TEXT = new Set(['script', 'style', 'textarea', 'title']);
const URL_ATTRS = new Set([
  'href',
  'xlink:href',
  'src',
  'poster',
  'action',
  'formaction',
  'data-src',
  'data-href',
]);
const SRCSET_ATTRS = new Set(['srcset', 'imagesrcset', 'data-srcset']);
const TYPES = {
  '.html': 'markup',
  '.htm': 'markup',
  '.svg': 'markup',
  '.css': 'css',
  '.js': 'script',
  '.mjs': 'script',
  '.json': 'data',
  '.webmanifest': 'data',
};

function decodeEntities(text) {
  return text.replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (match, name) => {
    if (name[0] !== '#') return ENTITIES[name.toLowerCase()] ?? match;
    const code = Number(/^#x/i.test(name) ? `0x${name.slice(2)}` : name.slice(1));
    return code <= 0x10ffff ? String.fromCodePoint(code) : match;
  });
}

export function safeDecode(text) {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

// A tolerant scanner, not an HTML parser: the site's HTML is hand-written. Returns one entry
// per opening or closing tag; script, style, textarea and title also carry their `text`.
function scanHtml(html) {
  const tags = [];
  const open = /<!--[\s\S]*?(?:-->|$)|<![^>]*>|<(\/?)([a-z][^\s/>]*)/gi;
  const attribute = /[\s/]*(?:([^\s/>][^\s/>=]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?)?/y;
  let match;
  while ((match = open.exec(html))) {
    const [, slash, rawName] = match;
    if (rawName === undefined) continue;
    const tag = { name: rawName.toLowerCase(), closing: slash === '/', attrs: new Map(), text: '' };
    attribute.lastIndex = open.lastIndex;
    let found;
    while ((found = attribute.exec(html))[1] !== undefined) {
      const key = found[1].toLowerCase();
      const value = found[2] ?? found[3] ?? found[4] ?? '';
      if (!tag.attrs.has(key)) tag.attrs.set(key, decodeEntities(value));
    }
    open.lastIndex = attribute.lastIndex;
    tags.push(tag);
    if (!tag.closing && RAW_TEXT.has(tag.name)) {
      const end = new RegExp(`</${tag.name}(?=[\\s/>])`, 'gi');
      end.lastIndex = open.lastIndex;
      const stop = end.exec(html)?.index ?? html.length;
      tag.text = html.slice(open.lastIndex + 1, stop);
      open.lastIndex = stop;
    }
  }
  return tags;
}

/** Every `url()` and `@import` target in a stylesheet. */
function cssUrls(css) {
  const code = css.replace(
    /("(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*')|\/\*[\s\S]*?(?:\*\/|$)/g,
    (_, string) => string ?? ' ',
  );
  const urls = /@import\s+(?:"([^"]*)"|'([^']*)')|url\(\s*(?:"([^"]*)"|'([^']*)'|([^)]*?))\s*\)/gi;
  return Array.from(code.matchAll(urls), (match) => match.slice(1).find((url) => url !== undefined));
}

/** The URL of every candidate in a `srcset`. */
function srcsetUrls(value) {
  return Array.from(value.matchAll(/[\s,]*(\S*[^\s,])(?:,|[^,]*)/g), (match) => match[1]);
}

/** Scan string literals in the site's scripts, including inside template expressions. */
export function jsStrings(code) {
  const tokens =
    /\s+|\/\/[^\r\n\u2028\u2029]*|\/\*[\s\S]*?(?:\*\/|$)|"((?:\\[\s\S]|[^"\\\r\n])*)"|'((?:\\[\s\S]|[^'\\\r\n])*)'|[$\w]+|\?\.|\+\+|--|[^\s]/y;
  const templatePart = /((?:\\[\s\S]|[^`\\$]|\$(?!\{))*)(`|\$\{|$)/y;
  const regexLiteral = /\/(?:\\[^\r\n]|\[(?:\\[^\r\n]|[^\]\\\r\n])*\]|[^/\\[\r\n])+\/[a-z]*/iy;
  const controlHead = /^(if|while|for|with|switch|catch)$/;
  const expressionPunctuation = /^[({\[;,=:+*/%!&|^~?<>-]$/;
  const expressionKeyword = /^(await|case|delete|in|instanceof|new|return|throw|typeof|void|yield)$/;
  const statementStart = /^(;|do|else|finally|try)$/;
  const strings = [];
  let cursor = 0;

  function scanTemplate() {
    let string = '';
    while (cursor < code.length) {
      templatePart.lastIndex = cursor;
      const part = templatePart.exec(code);
      if (!part) break;
      cursor = templatePart.lastIndex;
      string += part[1];
      if (part[2] !== '${') break;
      // Keep interpolation boundaries so the resulting path is still recognized as dynamic.
      string += '${}';
      scan(true);
    }
    strings.push(string);
  }

  function scan(inTemplate = false) {
    const parens = [];
    const braces = [];
    let afterMemberAccess = false;
    let openingControlHead = false;
    let canStartRegex = true;
    let statement = !inTemplate;
    while (cursor < code.length) {
      tokens.lastIndex = cursor;
      const [token, doubleQuoted, singleQuoted] = tokens.exec(code);
      cursor = tokens.lastIndex;
      if (/^\s/.test(token) || token.startsWith('//') || token.startsWith('/*')) continue;
      if (token === '}' && inTemplate && braces.length === 0) return;

      // A slash after an expression is division. A control head starts a statement.
      if (token === '(') parens.push(openingControlHead);
      if (token === '{') braces.push(statement);
      const afterControl = token === ')' && parens.pop();
      const afterBlock = token === '}' && braces.pop();
      let tokenType = token;
      if (token === '/' && canStartRegex) {
        regexLiteral.lastIndex = cursor - 1;
        if (regexLiteral.test(code)) {
          cursor = regexLiteral.lastIndex;
          tokenType = 'regex';
        }
      }
      if (tokenType === '`') scanTemplate();
      else if (doubleQuoted !== undefined || singleQuoted !== undefined) {
        strings.push(doubleQuoted ?? singleQuoted);
      }
      statement =
        afterControl || afterBlock || (!afterMemberAccess && statementStart.test(tokenType)) ||
        (tokenType === '{' && statement);
      canStartRegex =
        statement || expressionPunctuation.test(tokenType) ||
        (!afterMemberAccess && expressionKeyword.test(tokenType));
      openingControlHead = !afterMemberAccess && controlHead.test(tokenType);
      afterMemberAccess = tokenType === '.' || tokenType === '?.';
    }
  }

  scan();
  return strings;
}

// Browsers drop tabs and newlines from URLs and read backslashes as slashes.
function cleanUrl(url) {
  const trimmed = url.replace(/[\t\n\r]/g, '').trim();
  return /^data:/i.test(trimmed) ? trimmed : trimmed.replaceAll('\\', '/');
}

/** Every URL in a page's attributes, style blocks and meta tags, with where it came from. */
function markupRefs(tags) {
  const refs = [];
  for (const tag of tags) {
    if (tag.closing) continue;
    const add = (attr, url) => refs.push({ url: cleanUrl(url), attr, tag });
    for (const [attr, value] of tag.attrs) {
      if (URL_ATTRS.has(attr) || (attr === 'data' && tag.name === 'object')) add(attr, value);
      else if (SRCSET_ATTRS.has(attr)) for (const url of srcsetUrls(value)) add(attr, url);
      else if (attr === 'style') for (const url of cssUrls(value)) add('css', url);
      else if (attr === 'content' && tag.name === 'meta') {
        const refresh = tag.attrs.get('http-equiv')?.toLowerCase() === 'refresh';
        add(attr, refresh ? (/url\s*=\s*['"]?([^'"]*)/i.exec(value)?.[1] ?? '') : value);
      }
    }
    if (tag.name === 'style') for (const url of cssUrls(tag.text)) add('css', url);
  }
  return refs;
}

/** Relative paths, with `/` separators, of every file under `dir`. */
async function listFiles(dir) {
  const entries = await fs.readdir(dir, { recursive: true, withFileTypes: true });
  return entries
    .filter((entry) => !entry.isDirectory())
    .map((entry) => path.relative(dir, path.join(entry.parentPath, entry.name)))
    .map((file) => file.split(path.sep).join('/'))
    .sort();
}

/**
 * Lists a site directory and scans its text files. `scripts` holds JS and JSON source,
 * whether it is a whole file or an inline <script>.
 */
export async function readSite(dir) {
  const files = await listFiles(dir);
  const sources = [];
  for (const file of files) {
    const type = TYPES[path.extname(file).toLowerCase()];
    if (!type) continue;
    const text = await fs.readFile(path.join(dir, file), 'utf8');
    const tags = type === 'markup' ? scanHtml(text) : [];
    let refs = [];
    if (type === 'markup') refs = markupRefs(tags);
    if (type === 'css') refs = cssUrls(text).map((url) => ({ url: cleanUrl(url), attr: 'css' }));
    const scripts =
      type === 'script' || type === 'data'
        ? [text]
        : tags.filter((tag) => tag.name === 'script' && !tag.closing).map((tag) => tag.text);
    sources.push({ path: file, type, tags, refs, scripts });
  }
  return { files, sources };
}

/** The `<name>` of a `media/<name>` reference, or null when the URL is not one. */
function mediaName(url) {
  let target = cleanUrl(url);
  const prefix = [SITE_URL, SITE_PATH].find((start) => target.startsWith(start));
  if (prefix) target = target.slice(prefix.length);
  target = target.split(/[?#]/)[0];
  if (/^([a-z][a-z0-9+.-]*:|\/)/i.test(target)) return null;
  // A stylesheet in a subdirectory reaches media/ through `../`.
  target = path.posix.normalize(target).replace(/^(\.\.\/)+/, '');
  if (!target.startsWith('media/') || target.endsWith('/')) return null;
  const name = safeDecode(target.slice('media/'.length));
  // `${...}` is a path a script computes, which can't be resolved here.
  return name.includes('${') || name.split('/').includes('..') ? null : name;
}

function referencedMedia(sources) {
  const names = new Set();
  for (const { refs, scripts } of sources) {
    const scriptUrls = scripts
      .flatMap(jsStrings)
      .flatMap((string) => string.replace(/\\(?=["'`])/g, '').match(/[^\s"'`<>(),]+/g) ?? [])
      .map((word) => word.replace(/^[-:\w]+=/, '')); // Unquoted HTML attributes.
    for (const url of [...refs.map((ref) => ref.url), ...scriptUrls]) {
      const name = mediaName(url);
      if (name) names.add(name);
    }
  }
  return [...names].sort();
}

function contains(parent, child) {
  const relative = path.relative(parent, child);
  return !path.isAbsolute(relative) && relative !== '..' && !relative.startsWith(`..${path.sep}`);
}

// Empties `outDir`, but only when it is missing, empty or an earlier build.
async function prepareOutDir(outDir, inputs) {
  for (const input of inputs) {
    if (contains(outDir, input) || contains(input, outDir)) {
      throw new Error(`${outDir} overlaps ${input}; not deleting anything`);
    }
  }
  let entries = [];
  try {
    entries = await fs.readdir(outDir);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  if (entries.length > 0 && !entries.includes('.nojekyll')) {
    throw new Error(
      `${outDir} is not empty and has no .nojekyll from an earlier build; not deleting anything`,
    );
  }
  await fs.mkdir(outDir, { recursive: true });
  // .nojekyll stays, so an interrupted build can still be rebuilt over.
  for (const entry of entries) {
    if (entry !== '.nojekyll') {
      await fs.rm(path.join(outDir, entry), { recursive: true, force: true });
    }
  }
  await fs.writeFile(path.join(outDir, '.nojekyll'), '');
}

/**
 * Builds the site. The docs pages, sitemap.xml and llms.txt are built only when `docsDir` is
 * given. `dateOf` is renderDocs's, and without it no page has a date.
 */
export async function build({ srcDir, imagesDir, outDir, docsDir, manifest, dateOf }) {
  const { sources } = await readSite(srcDir);
  // Whatever can fail comes before the output is emptied, so a failed build writes nothing.
  let docs = { pages: [], media: [] };
  if (docsDir) {
    const { renderDocs } = await import('./docs-pages.mjs');
    docs = await renderDocs({ docsDir, imagesDir, srcDir, manifest, dateOf });
  }
  const media = [...new Set([...referencedMedia(sources), ...docs.media])].sort();
  const missing = [];
  for (const name of media) {
    const found = await fs.stat(path.join(imagesDir, name)).then(
      (stats) => stats.isFile(),
      () => false,
    );
    if (!found) missing.push(`  media/${name}`);
  }
  if (missing.length > 0) {
    throw new Error(`referenced media missing from ${imagesDir}:\n${missing.join('\n')}`);
  }

  await prepareOutDir(outDir, [srcDir, imagesDir, ...(docsDir ? [docsDir] : [])]);
  const marker = path.join(path.resolve(srcDir), '.nojekyll');
  await fs.cp(srcDir, outDir, {
    recursive: true,
    dereference: true,
    filter: (source) => path.resolve(source) !== marker,
  });
  for (const name of media) {
    const target = path.join(outDir, 'media', name);
    await fs.mkdir(path.dirname(target), { recursive: true });
    await fs.copyFile(path.join(imagesDir, name), target);
  }
  for (const page of docs.pages) {
    const target = path.join(outDir, page.path);
    await fs.mkdir(path.dirname(target), { recursive: true });
    await fs.writeFile(target, page.html);
  }
  if (docs.sitemap) await fs.writeFile(path.join(outDir, 'sitemap.xml'), docs.sitemap);
  if (docs.llms) await fs.writeFile(path.join(outDir, 'llms.txt'), docs.llms);

  const files = [];
  for (const file of await listFiles(outDir)) {
    files.push({ path: file, bytes: (await fs.stat(path.join(outDir, file))).size });
  }
  return { files };
}

async function main() {
  // Stays 1 unless the build finishes. A promise that never settles leaves Node with nothing to
  // run, and it would otherwise exit 0 as though the build had worked.
  process.exitCode = 1;
  const site = path.resolve(import.meta.dirname, '..');
  const kilobytes = (bytes) => `${(bytes / 1000).toFixed(1).padStart(9)} kB`;
  try {
    const { default: manifest } = await import('../docs-manifest.mjs');
    const { gitDates } = await import('./git-dates.mjs');
    const { files } = await build({
      srcDir: path.join(site, 'src'),
      imagesDir: path.join(site, '..', 'docs', 'images'),
      outDir: path.join(site, 'dist'),
      docsDir: path.join(site, '..', 'docs'),
      manifest,
      dateOf: gitDates(path.dirname(site)),
    });
    for (const file of files) console.log(`${kilobytes(file.bytes)}  ${file.path}`);
    const total = files.reduce((sum, file) => sum + file.bytes, 0);
    console.log(`${kilobytes(total)}  total (${files.length} files)`);
    process.exitCode = 0;
  } catch (error) {
    console.error(error.message);
  }
}

// Not awaited: docs-pages.mjs imports this module, so a top-level await on a build that loads
// it would never settle.
if (import.meta.main) main();
