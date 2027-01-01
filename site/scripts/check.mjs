// Validates a built site and prints one line per problem. Each rule is one function.
import { promises as fs } from 'node:fs';
import path from 'node:path';
import siteManifest from '../docs-manifest.mjs';
import { SITE_PATH, SITE_URL, jsStrings, readSite, safeDecode } from './build.mjs';
import { manifestProblems } from './docs-pages.mjs';

const CLIPS = ['media/demo.webp', 'media/edit.webp', 'media/resume.webp', 'media/phone.webp'];
const LOADING_RELS = new Set([
  'stylesheet',
  'preload',
  'modulepreload',
  'prefetch',
  'prerender',
  'icon',
  'apple-touch-icon',
  'mask-icon',
  'manifest',
  'preconnect',
  'dns-prefetch',
]);
const LOADING_ATTRS = new Set([
  'src',
  'srcset',
  'imagesrcset',
  'poster',
  'data',
  'css',
  'data-src',
  'data-srcset',
]);
const FILE_ATTRS = new Set([
  'href',
  'xlink:href',
  'src',
  'srcset',
  'imagesrcset',
  'poster',
  'data',
  'css',
]);
const SITE_IMAGES = new Set(['og:image', 'twitter:image']);
const SHARE_METADATA = [
  ['property', 'og:title'],
  ['property', 'og:description'],
  ['property', 'og:site_name'],
  ['property', 'og:image:width'],
  ['property', 'og:image:height'],
  ['property', 'og:image:alt'],
  ['name', 'twitter:image:alt'],
];
const NETWORK_APIS = ['fetch(', 'XMLHttpRequest', 'sendBeacon', 'WebSocket', 'EventSource'];
// GitHub Pages' error page: not listed anywhere, so it needs no metadata of its own.
const NOT_FOUND = '404.html';

const quote = (value) => JSON.stringify(value);
const where = (ref) => (ref.attr === 'css' ? 'CSS url()' : `<${ref.tag.name} ${ref.attr}>`);
const isExternal = (url) => /^(https?:|\/\/)/i.test(url);
const hasScheme = (url) => /^([a-z][a-z0-9+.-]*:|\/\/)/i.test(url);
const isHref = (ref) => ref.attr === 'href' || ref.attr === 'xlink:href';
const rels = (tag) => (tag.attrs.get('rel') ?? '').toLowerCase().split(/\s+/);
const htmlPages = ({ sources }) => sources.filter((source) => /\.html?$/i.test(source.path));
const opening = (page, name) => page.tags.filter((tag) => !tag.closing && tag.name === name);
const listedPages = (site) => htmlPages(site).filter((page) => page.path !== NOT_FOUND);
const pageUrl = (file) => SITE_URL + file.replace(/(?<=^|\/)index\.html$/, '');
const isDay = (text) => {
  const time = /^\d{4}-\d\d-\d\d$/.test(text) ? Date.parse(text) : NaN;
  // Date.parse may roll 30 February over into March.
  return !Number.isNaN(time) && new Date(time).toISOString().startsWith(text);
};
const isLink = (ref) => isHref(ref) && (ref.tag.name === 'a' || ref.tag.name === 'area');
// A link that spells out this site's address, as a URL to resolve from the site's root, or null.
const ownAddress = (ref) =>
  isLink(ref) && ref.url.startsWith(SITE_URL) ? ref.url.slice(SITE_URL.length) : null;

/** The non-empty `content` of every `<meta {attribute}="{key}">`. */
const metaValues = (page, attribute, key) =>
  opening(page, 'meta')
    .filter((tag) => tag.attrs.get(attribute)?.toLowerCase() === key)
    .map((tag) => tag.attrs.get('content')?.trim())
    .filter(Boolean);

const idsOf = (page) =>
  new Set(
    page.tags
      .filter((tag) => !tag.closing && tag.attrs.has('id'))
      .map((tag) => tag.attrs.get('id')),
  );

// JSON-LD is data in a <script>, which the browser never runs.
const isJsonLd = (tag) =>
  tag.name === 'script' && tag.attrs.get('type')?.trim().toLowerCase() === 'application/ld+json';

/** The page's own <title>. An <svg> can hold one too, which is not the page's. */
function pageTitle(page) {
  let svgDepth = 0;
  for (const tag of page.tags) {
    if (tag.name === 'svg') svgDepth += tag.closing ? -1 : 1;
    else if (tag.name === 'title' && !tag.closing && svgDepth === 0) return tag.text.trim();
  }
  return '';
}

/** Whether the browser fetches this URL without the visitor asking. */
function loads(ref) {
  if (LOADING_ATTRS.has(ref.attr)) return true;
  if (!isHref(ref)) return false;
  if (ref.tag.name === 'link') return rels(ref.tag).some((rel) => LOADING_RELS.has(rel));
  return ['use', 'image', 'feimage', 'script'].includes(ref.tag.name);
}

/** Whether a URL names another file of this site, rather than a fragment or another scheme. */
function isLocalFile(ref) {
  if (hasScheme(ref.url) || /^[#?]/.test(ref.url)) return false;
  // An empty href is the current page and an empty url() is ignored; an empty src is broken.
  return ref.url !== '' || !(isHref(ref) || ref.attr === 'css');
}

/** The file `url` names when used in `from`, or null. A directory means its index.html. */
function resolveFile(files, from, url) {
  const target = path.posix.join(path.posix.dirname(from), safeDecode(url.split(/[?#]/)[0]));
  if (target === '..' || target.startsWith('../')) return null;
  if (files.has(target)) return target;
  const index = path.posix.join(target, 'index.html');
  return files.has(index) ? index : null;
}

// Rule 1: there is an index.html, and every page has its document basics. 404.html needs no
// description.
function documentBasics(site) {
  const pages = htmlPages(site);
  const problems = pages.some((page) => page.path === 'index.html') ? [] : ['index.html: missing'];
  for (const page of pages) {
    const report = (problem) => problems.push(`${page.path}: ${problem}`);
    const headings = opening(page, 'h1').length;
    if (!opening(page, 'html').some((tag) => tag.attrs.get('lang')?.trim())) {
      report('<html> has no lang');
    }
    if (!pageTitle(page)) report('no <title>');
    if (page.path !== NOT_FOUND && metaValues(page, 'name', 'description').length === 0) {
      report('no meta description');
    }
    if (metaValues(page, 'name', 'viewport').length === 0) report('no meta viewport');
    if (headings !== 1) report(`expected exactly one <h1>, found ${headings}`);
  }
  return problems;
}

// Rule 2: local references in HTML and CSS resolve, and so do links to this site's address.
// 404.html's local references are rule 11's.
function localReferences({ files, sources }) {
  const problems = [];
  for (const source of sources) {
    if (!/\.(html?|css)$/i.test(source.path)) continue;
    for (const ref of source.refs) {
      const own = ownAddress(ref);
      if (own === null) {
        // Root-relative URLs are rule 3's.
        if (source.path === NOT_FOUND || ref.url.startsWith('/')) continue;
        if (!FILE_ATTRS.has(ref.attr) || !isLocalFile(ref)) continue;
      }
      const [from, url] = own === null ? [source.path, ref.url] : ['index.html', own];
      if (!resolveFile(files, from, url)) {
        problems.push(`${source.path}: ${where(ref)} ${quote(ref.url)} does not resolve to a file`);
      }
    }
  }
  return problems;
}

// Rule 3: no root-relative URL and no <base>, except in 404.html.
function rootRelative({ sources }) {
  const problems = [];
  // Text such as a lone "/" (the search key) is not a URL.
  const looksRooted = (text) => /^\/[\w$.~-]/.test(text);
  for (const source of sources) {
    if (source.path === '404.html') continue;
    if (opening(source, 'base').length > 0) problems.push(`${source.path}: <base> is not allowed`);
    // A meta `content` is usually text, so it has to look like a path.
    const rooted = (ref) =>
      ref.attr === 'content' ? looksRooted(ref.url) : /^\/(?!\/)/.test(ref.url);
    const urls = source.refs.filter(rooted).map((ref) => ref.url);
    urls.push(...source.scripts.flatMap(jsStrings).filter(looksRooted));
    for (const url of urls) problems.push(`${source.path}: root-relative URL ${quote(url)}`);
  }
  return problems;
}

// Rule 4: nothing is loaded from another origin, and scripts make no requests.
function thirdParty({ sources }) {
  const problems = [];
  for (const source of sources) {
    for (const ref of source.refs) {
      if (loads(ref) && isExternal(ref.url)) {
        problems.push(`${source.path}: ${where(ref)} loads third-party ${quote(ref.url)}`);
      }
    }
    if (source.type === 'data') continue;
    const data = new Set(source.tags.filter(isJsonLd).map((tag) => tag.text));
    const scripts = source.scripts.filter((code) => !data.has(code));
    for (const api of NETWORK_APIS) {
      if (scripts.some((code) => code.includes(api))) {
        problems.push(`${source.path}: script uses ${api}`);
      }
    }
  }
  return problems;
}

// Rule 5: absolute URLs only where allowed, and share metadata points at this site.
function absoluteUrls({ files, sources }) {
  const problems = [];
  for (const source of sources) {
    const report = (problem) => problems.push(`${source.path}: ${problem}`);
    for (const ref of source.refs) {
      const { url, attr, tag } = ref;
      if (attr === 'css') continue;
      const property =
        tag.name === 'meta'
          ? (tag.attrs.get('property') ?? tag.attrs.get('name') ?? '').toLowerCase()
          : '';
      const canonical = tag.name === 'link' && attr === 'href' && rels(tag).includes('canonical');
      if (canonical || property === 'og:url' || SITE_IMAGES.has(property)) {
        const name = canonical ? 'canonical link' : property;
        if (!url.startsWith(SITE_URL)) {
          report(`${name} ${quote(url)} must start with ${SITE_URL}`);
        } else if (SITE_IMAGES.has(property)) {
          const file = safeDecode(url.slice(SITE_URL.length).split(/[?#]/)[0]);
          if (!files.has(file)) report(`${name} ${quote(url)} has no file in the build`);
        }
      } else if (isLink(ref)) {
        if (hasScheme(url) && !/^https:/i.test(url)) {
          report(`<${tag.name} href> ${quote(url)} must be https:`);
        }
      } else if (!loads(ref) && !/^(og|twitter):/.test(property) && isExternal(url)) {
        // Loaded URLs are rule 4's.
        report(`absolute URL ${quote(url)} is not allowed in ${where(ref)}`);
      }
    }
  }
  return problems;
}

// Rule 6: images have alt text (possibly empty) and their size.
function imageAttributes(site) {
  const problems = [];
  for (const page of htmlPages(site)) {
    for (const { attrs } of opening(page, 'img')) {
      const missing = ['width', 'height'].filter((name) => !attrs.get(name)?.trim());
      if (!attrs.has('alt')) missing.unshift('alt');
      for (const name of missing) {
        problems.push(`${page.path}: <img src=${quote(attrs.get('src') ?? '')}> has no ${name}`);
      }
    }
  }
  return problems;
}

// Rule 7: in-page anchors have a target, and ids are unique.
function anchors(site) {
  const problems = [];
  for (const page of htmlPages(site)) {
    const ids = new Set();
    for (const tag of page.tags) {
      const id = tag.closing ? undefined : tag.attrs.get('id');
      if (id === undefined) continue;
      if (ids.has(id)) problems.push(`${page.path}: duplicate id ${quote(id)}`);
      ids.add(id);
    }
    for (const ref of page.refs) {
      if (!isHref(ref) || !/^#./.test(ref.url)) continue;
      if (!ids.has(safeDecode(ref.url.slice(1)))) {
        problems.push(`${page.path}: href ${quote(ref.url)} has no matching id`);
      }
    }
  }
  return problems;
}

// Rule 8: links into the repository on GitHub, to view or edit, point at something that exists.
async function repositoryLinks({ sources, repoRoot }) {
  const problems = [];
  for (const source of sources) {
    for (const ref of source.refs) {
      if (!isHref(ref)) continue;
      const link = URL.parse(ref.url);
      if (link?.hostname !== 'github.com') continue;
      const inRepo = /^\/codemonkey800\/serv\/(?:blob|tree|edit)\/main(?:\/(.*))?$/;
      const match = inRepo.exec(link.pathname);
      if (!match) continue;
      const target = path.join(repoRoot, safeDecode(match[1] ?? ''));
      const inside = !path.relative(repoRoot, target).startsWith('..');
      const found = await fs.stat(target).then(
        () => inside,
        () => false,
      );
      if (!found) {
        problems.push(`${source.path}: link ${quote(ref.url)} names no file in the repository`);
      }
    }
  }
  return problems;
}

// Rule 9: what a copy button copies is in the README, so install commands can't drift.
async function copyCommands(site) {
  const readme = await fs.readFile(path.join(site.repoRoot, 'README.md'), 'utf8').catch(() => '');
  const unix = (text) => text.replaceAll('\r\n', '\n');
  const problems = [];
  for (const page of htmlPages(site)) {
    for (const tag of page.tags) {
      const value = tag.attrs.get('data-copy');
      if (value === undefined) continue;
      if (!value.trim() || !unix(readme).includes(unix(value))) {
        problems.push(`${page.path}: data-copy ${quote(value)} is not in README.md`);
      }
    }
  }
  return problems;
}

// Rule 10: at most one of the four clips on a page loads eagerly.
function eagerClips(site) {
  const problems = [];
  for (const page of htmlPages(site)) {
    const clipsOf = (tag) =>
      page.refs
        .filter((ref) => ref.tag === tag && (ref.attr === 'src' || ref.attr === 'srcset'))
        .map((ref) => {
          const url = ref.url.split(/[?#]/)[0];
          return url.startsWith(SITE_PATH)
            ? url.slice(SITE_PATH.length)
            : path.posix.join(path.posix.dirname(page.path), url);
        })
        .filter((file) => CLIPS.includes(file));
    const eager = new Set();
    const settle = (group) => {
      if (group?.image && !group.lazy) for (const clip of group.clips) eager.add(clip);
    };
    let picture = null;
    for (const tag of page.tags) {
      if (tag.name === 'picture') {
        settle(picture);
        picture = tag.closing ? null : { clips: [] };
        continue;
      }
      if (tag.closing || !(tag.name === 'img' || (picture && tag.name === 'source'))) continue;
      const group = picture ?? { clips: [] };
      group.clips.push(...clipsOf(tag));
      if (tag.name === 'img') {
        group.image = true;
        group.lazy = tag.attrs.get('loading')?.toLowerCase() === 'lazy';
      }
      if (!picture) settle(group);
    }
    settle(picture);
    if (eager.size > 1) {
      const names = [...eager].join(', ');
      problems.push(`${page.path}: only one clip may load without loading="lazy", not ${names}`);
    }
  }
  return problems;
}

// Rule 11: GitHub Pages serves 404.html at any depth, so its local URLs start with /serv/.
function notFoundPage({ files, sources }) {
  const page = sources.find((source) => source.path === '404.html');
  const problems = [];
  for (const ref of page?.refs ?? []) {
    if (ref.attr === 'content' || !isLocalFile(ref)) continue;
    const found = `404.html: ${where(ref)} ${quote(ref.url)}`;
    if (!ref.url.startsWith(SITE_PATH)) problems.push(`${found} must start with ${SITE_PATH}`);
    else if (!resolveFile(files, 'index.html', ref.url.slice(SITE_PATH.length))) {
      problems.push(`${found} does not resolve to a file`);
    }
  }
  return problems;
}

// Rule 12: a #fragment in a link to a page names an id on that page. A bare #fragment is
// rule 7's, and a link to a page that doesn't exist is rule 2's.
function pageAnchors(site) {
  const pages = new Map(htmlPages(site).map((page) => [page.path, page]));
  const problems = [];
  for (const page of pages.values()) {
    for (const ref of page.refs) {
      const hash = ref.url.indexOf('#') + 1;
      const own = ownAddress(ref);
      if (!isLink(ref) || hash === 0 || hash === ref.url.length) continue;
      if (own === null && !isLocalFile(ref)) continue;
      let from = page.path;
      let url = ref.url;
      if (own !== null) {
        from = 'index.html';
        url = own;
      } else if (from === NOT_FOUND && url.startsWith(SITE_PATH)) {
        // 404.html's local URLs start with /serv/ (rule 11), and no other page's start with /.
        from = 'index.html';
        url = url.slice(SITE_PATH.length);
      } else if (url.startsWith('/')) continue;
      const target = pages.get(resolveFile(site.files, from, url));
      if (target && !idsOf(target).has(safeDecode(ref.url.slice(hash)))) {
        problems.push(
          `${page.path}: <a href> ${quote(ref.url)} has no matching id in ${target.path}`,
        );
      }
    }
  }
  return problems;
}

// Rule 13: every page but 404.html has a canonical link and og:url that are its own address,
// the other share metadata, and a title and description no other page has. An address outside the
// site is rule 5's.
function pageMetadata(site) {
  const problems = [];
  const titles = new Map();
  const descriptions = new Map();
  for (const page of listedPages(site)) {
    const report = (problem) => problems.push(`${page.path}: ${problem}`);
    const url = pageUrl(page.path);
    const canonical = opening(page, 'link')
      .filter((tag) => rels(tag).includes('canonical'))
      .map((tag) => tag.attrs.get('href') ?? '');
    for (const [name, values] of [
      ['canonical link', canonical],
      ['og:url', metaValues(page, 'property', 'og:url')],
    ]) {
      if (values.length === 0) report(`no ${name}`);
      for (const value of values) {
        if (value !== url && value.startsWith(SITE_URL)) {
          report(`${name} ${quote(value)} must be ${quote(url)}`);
        }
      }
    }
    for (const [attribute, name] of SHARE_METADATA) {
      if (metaValues(page, attribute, name).length === 0) report(`no ${name}`);
    }
    for (const [name, value, seen] of [
      ['<title>', pageTitle(page), titles],
      ['meta description', metaValues(page, 'name', 'description')[0], descriptions],
    ]) {
      if (!value) continue; // Rule 1's.
      if (seen.has(value)) report(`same ${name} as ${seen.get(value)}`);
      else seen.set(value, page.path);
    }
  }
  return problems;
}

// Rule 14: sitemap.xml lists the address of every page but 404.html, once, and nothing else.
// A build with pages under docs/ must have one. A <lastmod> is a real day, as YYYY-MM-DD.
async function sitemap(site) {
  const pages = listedPages(site);
  if (!site.files.has('sitemap.xml')) {
    return pages.some((page) => page.path.startsWith('docs/')) ? ['sitemap.xml: missing'] : [];
  }
  const xml = await fs.readFile(path.join(site.distDir, 'sitemap.xml'), 'utf8');
  const entries = xml.replace(/<!--[\s\S]*?-->/g, '');
  const locations = entries.matchAll(/<loc>\s*([^<]*?)\s*<\/loc>/g);
  const expected = new Set(pages.map((page) => pageUrl(page.path)));
  const listed = new Set();
  const problems = [];
  const report = (url, problem) => problems.push(`sitemap.xml: ${quote(url)} ${problem}`);
  for (const [, url] of locations) {
    if (listed.has(url)) report(url, 'is listed twice');
    else if (!expected.has(url)) report(url, 'is not the address of a page');
    listed.add(url);
  }
  for (const url of expected) if (!listed.has(url)) report(url, 'is missing');
  for (const [, date] of entries.matchAll(/<lastmod>\s*([^<]*?)\s*<\/lastmod>/g)) {
    if (!isDay(date)) report(date, 'is not a YYYY-MM-DD date');
  }
  return problems;
}

// Rule 15: every docs/*.md in the repository is a guide in the manifest or left out of it, never
// both, every file the manifest names exists, and every guide has its page.
async function guidesManifest({ files, repoRoot, manifest }) {
  const problems = await manifestProblems({ docsDir: path.join(repoRoot, 'docs'), manifest });
  for (const { file } of manifest.groups.flatMap((group) => group.guides)) {
    const page = `docs/${file.replace(/\.md$/, '')}/index.html`;
    if (!files.has(page)) problems.push(`docs/${file}: the build has no ${page}`);
  }
  return problems;
}

// Rule 16: every page but 404.html has JSON-LD that parses and describes that page: a `url` is
// the page's address, a breadcrumb trail leads to it through pages of the site, and an `image` is
// in the build.
function structuredData(site) {
  const problems = [];
  const addresses = new Set(listedPages(site).map((page) => pageUrl(page.path)));
  for (const page of htmlPages(site)) {
    const report = (problem) => problems.push(`${page.path}: JSON-LD ${problem}`);
    const blocks = page.tags.filter((tag) => !tag.closing && isJsonLd(tag));
    if (blocks.length === 0 && page.path !== NOT_FOUND) report('is missing');
    const url = pageUrl(page.path);
    for (const { text } of blocks) {
      let data;
      try {
        data = JSON.parse(text);
      } catch (error) {
        report(`does not parse: ${error.message}`);
        continue;
      }
      if (data?.['@context'] !== 'https://schema.org') {
        report('has no "@context" of "https://schema.org"');
        continue;
      }
      for (const node of data['@graph'] ?? [data]) {
        const type = node['@type'];
        if (!type) report('has an item with no "@type"');
        if (type === 'BreadcrumbList') {
          const trail = (node.itemListElement ?? []).map((entry) => entry.item);
          if (trail.at(-1) !== url) report(`breadcrumbs must end at ${quote(url)}`);
          for (const item of trail.slice(0, -1)) {
            if (!addresses.has(item)) report(`breadcrumb ${quote(item)} is not a page`);
          }
        } else if (node.url !== url) {
          report(`${type} url ${quote(node.url)} must be ${quote(url)}`);
        }
        if (node.image === undefined) continue;
        const image = String(node.image);
        if (!image.startsWith(SITE_URL) || !site.files.has(image.slice(SITE_URL.length))) {
          report(`image ${quote(image)} has no file in the build`);
        }
      }
    }
  }
  return problems;
}

// Rule 17: a build with guides has an llms.txt that starts with a name and a summary and lists
// every guide once, and nothing else.
async function llmsTxt({ files, distDir, manifest }) {
  const expected = new Set(
    manifest.groups
      .flatMap((group) => group.guides)
      .map(({ file }) => pageUrl(`docs/${file.replace(/\.md$/, '')}/index.html`)),
  );
  if (!files.has('llms.txt')) return expected.size > 0 ? ['llms.txt: missing'] : [];
  const text = await fs.readFile(path.join(distDir, 'llms.txt'), 'utf8');
  const problems = [];
  if (!/^# \S.*\n\n> \S/.test(text)) {
    problems.push('llms.txt: must start with a "# " heading and a "> " summary');
  }
  const listed = new Set();
  const report = (url, problem) => problems.push(`llms.txt: ${quote(url)} ${problem}`);
  for (const [, url] of text.matchAll(/^- \[.+?\]\(([^)]*)\): \S/gm)) {
    if (listed.has(url)) report(url, 'is listed twice');
    else if (!expected.has(url)) report(url, 'is not the address of a guide');
    listed.add(url);
  }
  for (const url of expected) if (!listed.has(url)) report(url, 'is missing');
  return problems;
}

const RULES = [
  documentBasics,
  localReferences,
  rootRelative,
  thirdParty,
  absoluteUrls,
  imageAttributes,
  anchors,
  repositoryLinks,
  copyCommands,
  eagerClips,
  notFoundPage,
  pageAnchors,
  pageMetadata,
  sitemap,
  guidesManifest,
  structuredData,
  llmsTxt,
];

export async function check({ distDir, repoRoot, manifest = siteManifest }) {
  const { files, sources } = await readSite(distDir).catch((error) => {
    if (error.code !== 'ENOENT') throw error;
    return { files: [], sources: [] };
  });
  const site = { files: new Set(files), sources, distDir, repoRoot, manifest };
  const problems = [];
  for (const rule of RULES) problems.push(...(await rule(site)));
  return [...new Set(problems)];
}

if (import.meta.main) {
  const site = path.resolve(import.meta.dirname, '..');
  const problems = await check({
    distDir: path.join(site, 'dist'),
    repoRoot: path.dirname(site),
  });
  for (const problem of problems) console.log(problem);
  if (problems.length > 0) {
    console.error(`${problems.length} problem(s) in site/dist`);
    process.exitCode = 1;
  } else {
    console.log('site/dist passes every check');
  }
}
