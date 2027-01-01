import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { check } from './check.mjs';

const SITE = 'https://codemonkey800.github.io/serv/';
const REPO = 'https://github.com/codemonkey800/serv';

const url = (file) => SITE + file.replace(/index\.html$/, '');
const canonical = (href) => `<link rel="canonical" href="${href}">`;
const ogUrl = (href) => `<meta property="og:url" content="${href}">`;
const share = `<meta property="og:title" content="serv">
  <meta property="og:description" content="A file server you can look at.">
  <meta property="og:site_name" content="serv">
  <meta property="og:image:width" content="2">
  <meta property="og:image:height" content="1">
  <meta property="og:image:alt" content="A folder">
  <meta name="twitter:image:alt" content="A folder">`;
const jsonLd = (data) => `<script type="application/ld+json">${JSON.stringify(data)}</script>`;
const described = (address) =>
  jsonLd({ '@context': 'https://schema.org', '@type': 'WebPage', url: address });

// A page with everything rules 1, 13 and 16 ask of the one at `file`. `address` is its canonical
// link and og:url, and `data` its JSON-LD, for the tests that bring their own.
const page = (
  body = '',
  head = '',
  { file = 'index.html', address = canonical(url(file)) + ogUrl(url(file)), data = described(url(file)) } = {},
) => `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="description" content="What ${file} is about.">
  <title>serv: ${file}</title>
  ${share}
  ${address}
  ${data}
  ${head}
</head>
<body><h1>serv</h1>${body}</body>
</html>`;

// 404.html: no description, canonical link or share metadata.
const notFound = (body = '') => `<!doctype html>
<html lang="en">
<head><meta name="viewport" content="width=device-width"><title>404</title></head>
<body><h1>Page not found.</h1>${body}</body>
</html>`;

const sitemap = (...files) => `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${files.map((file) => `  <url><loc>${url(file)}</loc></url>`).join('\n')}
</urlset>`;

// Pages holding the given bodies, and the sitemap.xml that lists them and the landing page.
const nested = (bodies) => ({
  ...Object.fromEntries(
    Object.entries(bodies).map(([file, body]) => [file, page(body, '', { file })]),
  ),
  'sitemap.xml': sitemap('index.html', ...Object.keys(bodies).filter((f) => f !== 'index.html')),
});

const llms = (...names) =>
  `# serv\n\n> A file server.\n\n## Guides\n\n${names
    .map((name) => `- [Guide ${name}](${url(`docs/${name}/index.html`)}): About ${name}.\n`)
    .join('')}`;

const image = (src, extra = '') => `<img src="${src}" alt="" width="1" height="1" ${extra}>`;

// For rule 15, a manifest of the given guides. The other rules are tested with no guides.
const manifest = (guides = [], excluded = []) => ({
  groups: [{ title: 'Guides', guides: guides.map((file) => ({ file })) }],
  excluded: excluded.map((file) => ({ file })),
});

async function write(root, files) {
  for (const [name, content] of Object.entries(files)) {
    const target = path.join(root, name);
    await fs.mkdir(path.dirname(target), { recursive: true });
    await fs.writeFile(target, content);
  }
}

async function temp(t) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'serv-check-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  return root;
}

// Checks a dist holding `dist` (plus a plain index.html unless it brings its own).
async function run(t, dist, repo = {}, guides = manifest()) {
  const root = await temp(t);
  const distDir = path.join(root, 'dist');
  const repoRoot = path.join(root, 'repo');
  await fs.mkdir(repoRoot);
  await write(distDir, { 'index.html': page(), ...dist });
  await write(repoRoot, repo);
  return check({ distDir, repoRoot, manifest: guides });
}

// Each pattern must match its own problem line, and there must be no other lines.
function reports(problems, ...patterns) {
  assert.equal(problems.length, patterns.length, problems.join('\n'));
  for (const pattern of patterns) {
    assert.ok(
      problems.some((line) => pattern.test(line)),
      `${pattern} matches none of:\n${problems.join('\n')}`,
    );
  }
}

test('rule 1 fails on missing document basics', async (t) => {
  const head = `${canonical(SITE)}${ogUrl(SITE)}${share}${described(SITE)}<meta name="description" content="">`;
  const html = `<html><head>${head}</head><body><svg><title>icon`;
  reports(
    await run(t, { 'index.html': `${html}</title></svg><h1>a</h1><h1>b</h1></body></html>` }),
    /^index\.html: <html> has no lang$/,
    /^index\.html: no <title>$/,
    /^index\.html: no meta description$/,
    /^index\.html: no meta viewport$/,
    /^index\.html: expected exactly one <h1>, found 2$/,
  );
});

test('rule 1 checks every page, and asks no description of 404.html', async (t) => {
  const svgTitle = '<svg><title>Diagram</title></svg>';
  const bare = `<html><head>${canonical(url('docs/a/index.html'))}${ogUrl(url('docs/a/index.html'))}
    ${share}${described(url('docs/a/index.html'))}</head><body>${svgTitle}</body></html>`;
  reports(
    await run(t, {
      'docs/a/index.html': bare,
      '404.html': '<html lang="en"><body><h1>a</h1></body></html>',
      'sitemap.xml': sitemap('index.html', 'docs/a/index.html'),
    }),
    /^docs\/a\/index\.html: <html> has no lang$/,
    /^docs\/a\/index\.html: no <title>$/,
    /^docs\/a\/index\.html: no meta description$/,
    /^docs\/a\/index\.html: no meta viewport$/,
    /^docs\/a\/index\.html: expected exactly one <h1>, found 0$/,
    /^404\.html: no <title>$/,
    /^404\.html: no meta viewport$/,
  );
});

test('rule 1 fails when index.html is missing', async (t) => {
  const root = await temp(t);
  const distDir = path.join(root, 'dist');
  const problems = await check({ distDir, repoRoot: root, manifest: manifest() });
  reports(problems, /^index\.html: missing$/);
});

test('rule 1 passes on a page with all of them', async (t) => {
  reports(await run(t, {}));
});

test('rule 2 fails on references that resolve to nothing', async (t) => {
  const body = `<a href="gone.html">x</a>${image('a.png', 'srcset="a.png 1x, b.png 2x"')}
    <video poster="c.jpg"></video>${image('../outside.png')}`;
  reports(
    await run(t, {
      'index.html': page(body),
      'a.png': '',
      'styles.css': '@import "more.css"; p { background: url( "bg.png" ) }',
    }),
    /^index\.html: <a href> "gone\.html" does not resolve/,
    /^index\.html: <img srcset> "b\.png" does not resolve/,
    /^index\.html: <video poster> "c\.jpg" does not resolve/,
    /^index\.html: <img src> "\.\.\/outside\.png" does not resolve/,
    /^styles\.css: CSS url\(\) "more\.css" does not resolve/,
    /^styles\.css: CSS url\(\) "bg\.png" does not resolve/,
  );
});

test('rule 2 passes on resolving references, queries, hashes and folders', async (t) => {
  const body = `<a href="./">home</a><a href="docs/">docs</a><a href="?q=1">q</a><a href="#">top</a>
    <a href="docs/index.html?x=1#y">y</a>${image('my%20shot.png?v=2', 'srcset="data:,x 1x"')}`;
  reports(
    await run(t, {
      'index.html': page(body, '<link rel="stylesheet" href="css/styles.css">'),
      'docs/index.html': page('<a href="../index.html" id="y">up</a>', '', {
        file: 'docs/index.html',
      }),
      'sitemap.xml': sitemap('index.html', 'docs/index.html'),
      'my shot.png': '',
      'css/styles.css': 'p { background: url(../my%20shot.png), url(data:image/png;base64,AA) }',
    }),
  );
});

test('rule 2 resolves references from the folder of a nested page', async (t) => {
  const styles = '<link rel="stylesheet" href="../../styles.css">';
  const links = `<a href="../auth/">auth</a><a href="../">docs</a><a href="../../">home</a>
    <a href="../../#install">install</a>${image('../../media/a.png')}`;
  const broken = `<a href="../gone/">x</a><a href="../../../">y</a>${image('media/a.png')}`;
  reports(
    await run(t, {
      ...nested({
        'index.html': '<h2 id="install">Install</h2>',
        'docs/index.html': '',
        'docs/auth/index.html': '',
        'docs/a/index.html': '',
        'docs/b/index.html': broken,
      }),
      'docs/a/index.html': page(links, styles, { file: 'docs/a/index.html' }),
      'styles.css': '',
      'media/a.png': '',
    }),
    /^docs\/b\/index\.html: <a href> "\.\.\/gone\/" does not resolve/,
    /^docs\/b\/index\.html: <a href> "\.\.\/\.\.\/\.\.\/" does not resolve/,
    /^docs\/b\/index\.html: <img src> "media\/a\.png" does not resolve/,
  );
});

test("rule 2 resolves links to the site's own address from its root", async (t) => {
  const body = `<a href="${SITE}">home</a><a href="${SITE}docs/a/?q=1">a</a>
    <a href="${SITE}docs/gone/">x</a>`;
  reports(
    await run(t, {
      ...nested({ 'docs/a/index.html': body }),
      '404.html': notFound(`<a href="${SITE}lost.html">y</a>`),
    }),
    /^docs\/a\/index\.html: <a href> ".*\/serv\/docs\/gone\/" does not resolve to a file$/,
    /^404\.html: <a href> ".*\/serv\/lost\.html" does not resolve to a file$/,
  );
});

test('rule 3 fails on root-relative URLs and <base>', async (t) => {
  reports(
    await run(t, {
      'index.html': page('<a href="/docs">x</a>', '<base href="./">'),
      'styles.css': 'p { background: url(/bg.png) }',
      'main.js': "const home = '/home';",
    }),
    /^index\.html: <base> is not allowed$/,
    /^index\.html: root-relative URL "\/docs"$/,
    /^styles\.css: root-relative URL "\/bg\.png"$/,
    /^main\.js: root-relative URL "\/home"$/,
  );
});

test('rule 3 passes on relative URLs, a lone slash and 404.html', async (t) => {
  reports(
    await run(t, {
      'main.js': "if (key === '/') open('docs/a'); // '/not-a-url'",
      '404.html': notFound('<a href="/serv/">home</a>'),
    }),
  );
});

test('rule 3 fails on a root-relative URL in a nested page', async (t) => {
  reports(
    await run(t, nested({ 'docs/a/index.html': '<a href="/serv/">home</a>' })),
    /^docs\/a\/index\.html: root-relative URL "\/serv\/"$/,
  );
});

test('rule 4 fails on third-party subresources and network APIs', async (t) => {
  const head = `<link rel="preconnect" href="https://fonts.example">
    <link rel="shortcut icon" href="//cdn.example/i.ico">
    <script src="https://cdn.example/a.js"></script>
    <script>new EventSource('e')</script>`;
  const body = image('http://cdn.example/a.png', 'srcset="//cdn.example/b.png 2x"');
  reports(
    await run(t, {
      'index.html': page(`${body}<video poster="HTTPS://cdn.example/p.jpg"></video>`, head),
      'styles.css': '@import url(https://cdn.example/a.css);',
      'main.js': 'fetch(a); new XMLHttpRequest(); navigator.sendBeacon(a); new WebSocket(a);',
    }),
    /^index\.html: <link href> loads third-party "https:\/\/fonts\.example"/,
    /^index\.html: <link href> loads third-party "\/\/cdn\.example\/i\.ico"/,
    /^index\.html: <script src> loads third-party/,
    /^index\.html: <img src> loads third-party/,
    /^index\.html: <img srcset> loads third-party/,
    /^index\.html: <video poster> loads third-party/,
    /^index\.html: script uses EventSource$/,
    /^styles\.css: CSS url\(\) loads third-party/,
    /^main\.js: script uses fetch\($/,
    /^main\.js: script uses XMLHttpRequest$/,
    /^main\.js: script uses sendBeacon$/,
    /^main\.js: script uses WebSocket$/,
  );
});

test('rule 4 passes on local subresources and plain links', async (t) => {
  const head = `<link rel="icon" href="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg'/>">
    <link rel="stylesheet" href="styles.css"><script src="main.js"></script>`;
  reports(
    await run(t, {
      'index.html': page(`<a href="${REPO}">code</a>`, head),
      'styles.css': '/* url(https://cdn.example/old.png) */',
      'main.js': 'document.title = "serv";',
    }),
  );
});

test('rule 5 fails on absolute URLs outside the allowed places', async (t) => {
  const head = `<link rel="canonical" href="https://example.com/">
    <meta property="og:url" content="index.html">
    <meta property="og:image" content="${SITE}media/none.png">
    <meta name="twitter:image" content="https://example.com/a.png">
    <link rel="alternate" href="https://example.com/feed">
    <meta name="author" content="https://example.com/me">
    <meta http-equiv="refresh" content="0; url=https://example.com/next">`;
  const body = `<a href="http://example.com">a</a><a href="//example.com">b</a>
    <a href="mailto:a@example.com">c</a><form action="https://example.com/f"></form>`;
  reports(
    await run(t, { 'index.html': page(body, head, { address: '' }) }),
    /^index\.html: canonical link .* must start with/,
    /^index\.html: og:url "index\.html" must start with/,
    /^index\.html: og:image .* has no file in the build$/,
    /^index\.html: twitter:image .* must start with/,
    /^index\.html: absolute URL "https:\/\/example\.com\/feed"/,
    /^index\.html: absolute URL "https:\/\/example\.com\/me"/,
    /^index\.html: absolute URL "https:\/\/example\.com\/next"/,
    /^index\.html: <a href> "http:\/\/example\.com" must be https:$/,
    /^index\.html: <a href> "\/\/example\.com" must be https:$/,
    /^index\.html: <a href> "mailto:a@example\.com" must be https:$/,
    /^index\.html: absolute URL "https:\/\/example\.com\/f"/,
  );
});

test('rule 5 passes on https links, the canonical link and share metadata', async (t) => {
  const head = `<link rel="canonical" href="${SITE}">
    <meta property="og:url" content="${SITE}">
    <meta property="og:image" content="${SITE}media/card.png?v=1">
    <meta name="twitter:image" content="${SITE}media/card.png">
    <meta property="og:see_also" content="https://example.com/">
    <meta name="twitter:card" content="summary_large_image">`;
  reports(
    await run(t, {
      'index.html': page('<a href="https://example.com">a</a>', head),
      'media/card.png': '',
    }),
  );
});

test('rule 6 fails on images without alt, width or height', async (t) => {
  reports(
    await run(t, { 'index.html': page('<img src="a.png">'), 'a.png': '' }),
    /^index\.html: <img src="a\.png"> has no alt$/,
    /^index\.html: <img src="a\.png"> has no width$/,
    /^index\.html: <img src="a\.png"> has no height$/,
  );
});

test('rule 6 passes with an empty alt', async (t) => {
  reports(
    await run(t, { 'index.html': page('<img src="a.png" alt width="2" height="3">'), 'a.png': '' }),
  );
});

test('rule 7 fails on a dangling anchor and a duplicate id', async (t) => {
  const body = '<a href="#nope">x</a><p id="a"></p><div id="a"></div>';
  reports(
    await run(t, { 'index.html': page(body) }),
    /^index\.html: href "#nope" has no matching id$/,
    /^index\.html: duplicate id "a"$/,
  );
});

test('rule 7 passes on matching anchors, including inside SVG', async (t) => {
  const body = `<a href="#install">x</a><h2 id="install">Install</h2>
    <svg><symbol id="icon"></symbol><use href="#icon"/></svg>`;
  reports(await run(t, { 'index.html': page(body) }));
});

test('rule 7 checks each nested page on its own', async (t) => {
  const body = '<main id="main"><a href="#main">a</a></main>';
  reports(
    await run(t, {
      ...nested({
        'index.html': body,
        'docs/a/index.html': body,
        'docs/b/index.html': `${body}<a href="#install">x</a><h2 id="main">Main</h2>`,
      }),
    }),
    /^docs\/b\/index\.html: href "#install" has no matching id$/,
    /^docs\/b\/index\.html: duplicate id "main"$/,
  );
});

test('rule 8 fails on repository links to missing paths', async (t) => {
  const body = `<a href="${REPO}/blob/main/docs/gone.md">a</a>
    <a href="${REPO}/tree/main/gone">b</a><a href="${REPO}/edit/main/docs/typo.md">c</a>`;
  reports(
    await run(t, { 'index.html': page(body) }),
    /^index\.html: link ".*edit\/main\/docs\/typo\.md" names no file/,
    /^index\.html: link ".*docs\/gone\.md" names no file/,
    /^index\.html: link ".*tree\/main\/gone" names no file/,
  );
});

test('rule 8 passes on repository links to existing paths', async (t) => {
  const body = `<a href="${REPO}">repo</a><a href="${REPO}/blob/main/docs/api.md?plain=1#x">a</a>
    <a href="${REPO}/tree/main/docs/">b</a><a href="${REPO}/releases/latest">c</a>
    <a href="${REPO}/edit/main/docs/api.md">d</a>`;
  const repo = { 'docs/api.md': '' };
  reports(await run(t, { 'index.html': page(body) }, repo, manifest([], ['api.md'])));
});

const readme = { 'README.md': 'Run:\r\n\r\nscoop add a "b" && x\r\nscoop install serv-cli\r\n' };

test('rule 9 fails on a copied command that is not in the README', async (t) => {
  const body = '<button data-copy="brew install serv">Copy</button>';
  reports(
    await run(t, { 'index.html': page(body) }, readme),
    /^index\.html: data-copy "brew install serv" is not in README\.md$/,
  );
});

test('rule 9 passes on a decoded, multi-line README command', async (t) => {
  const command = 'scoop add a &quot;b&quot; &amp;&#38; x&#10;scoop install serv-cli';
  const body = `<button data-copy="${command}">Copy</button>`;
  reports(await run(t, { 'index.html': page(body) }, readme));
});

const clips = {
  'media/demo.webp': '',
  'media/edit.webp': '',
  'media/resume.webp': '',
  'media/phone.webp': '',
  'still.png': '',
};
const picture = (clip, extra) =>
  `<picture><source srcset="media/${clip}.webp">${image('still.png', extra)}</picture>`;

test('rule 10 fails when two clips load eagerly', async (t) => {
  const body = picture('demo') + image('media/edit.webp');
  reports(
    await run(t, { ...clips, 'index.html': page(body) }),
    /^index\.html: only one clip .* not media\/demo\.webp, media\/edit\.webp$/,
  );
});

test('rule 10 passes when all but one clip is lazy', async (t) => {
  const body =
    picture('demo') +
    picture('edit', 'loading="lazy"') +
    picture('resume', 'loading="LAZY"') +
    image('media/phone.webp', 'loading="lazy"') +
    image('./media/demo.webp');
  reports(await run(t, { ...clips, 'index.html': page(body) }));
});

test('rule 10 counts the clips of a nested page from its folder', async (t) => {
  const two = image('../../media/demo.webp') + image('../../media/phone.webp');
  const one = image('../../media/demo.webp') + image('../../media/phone.webp', 'loading="lazy"');
  reports(
    await run(t, { ...clips, ...nested({ 'docs/a/index.html': two, 'docs/b/index.html': one }) }),
    /^docs\/a\/index\.html: only one clip .* not media\/demo\.webp, media\/phone\.webp$/,
  );
});

test('rule 11 fails on 404.html URLs outside /serv/ or unresolved', async (t) => {
  const body = `<link rel="stylesheet" href="styles.css"><a href="/">home</a>
    <img src="/serv/gone.png" alt="" width="1" height="1">`;
  reports(
    await run(t, { '404.html': notFound(body), 'styles.css': '' }),
    /^404\.html: <link href> "styles\.css" must start with \/serv\/$/,
    /^404\.html: <a href> "\/" must start with \/serv\/$/,
    /^404\.html: <img src> "\/serv\/gone\.png" does not resolve to a file$/,
  );
});

test('rule 11 passes on /serv/ URLs, anchors and external links', async (t) => {
  const body = `<link rel="stylesheet" href="/serv/styles.css"><a href="/serv/">home</a>
    <a href="/serv/#install">install</a><a href="#main" id="main">skip</a><a href="${REPO}">x</a>`;
  reports(
    await run(t, {
      'index.html': page('<h2 id="install">Install</h2>'),
      '404.html': notFound(body),
      'styles.css': '',
    }),
  );
});

test('rule 12 fails on a fragment the linked page does not have', async (t) => {
  reports(
    await run(
      t,
      nested({
        'docs/a/index.html': '<a href="../b/#missing">x</a>',
        'docs/b/index.html': '<h2 id="present">Present</h2>',
      }),
    ),
    /^docs\/a\/index\.html: <a href> "\.\.\/b\/#missing" has no matching id in docs\/b\/index\.html$/,
  );
});

test('rule 12 fails on links home, to itself by path, and from 404.html', async (t) => {
  reports(
    await run(t, {
      ...nested({
        'docs/a/index.html': '<a href="../../#nope">x</a><a href="./?v=1#gone">y</a>',
      }),
      '404.html': notFound('<a href="/serv/#lost">z</a>'),
    }),
    /^docs\/a\/index\.html: <a href> "\.\.\/\.\.\/#nope" has no matching id in index\.html$/,
    /^docs\/a\/index\.html: <a href> "\.\/\?v=1#gone" .* in docs\/a\/index\.html$/,
    /^404\.html: <a href> "\/serv\/#lost" has no matching id in index\.html$/,
  );
});

test('rule 12 passes on matching fragments and links with none to match', async (t) => {
  const body = `<a href="../b/#caf%C3%A9">a</a><a href="../b/index.html#form">b</a>
    <a href="../b/#">c</a><a href="../b/">d</a><a href="../../shape.svg#part">e</a>
    <a href="https://example.com/#nope">f</a>`;
  reports(
    await run(t, {
      ...nested({
        'docs/a/index.html': body,
        'docs/b/index.html': '<h2 id="café">Café</h2><a id="form"></a>',
      }),
      'shape.svg': '<svg/>',
    }),
  );
});

test('rule 12 leaves a link to a missing page to rule 2', async (t) => {
  reports(
    await run(t, nested({ 'docs/a/index.html': '<a href="../gone/#x">x</a>' })),
    /^docs\/a\/index\.html: <a href> "\.\.\/gone\/#x" does not resolve to a file$/,
  );
});

test("rule 12 checks the fragment of a link to the site's own address", async (t) => {
  const body = `<a href="${url('docs/b/index.html')}#present">a</a><a href="${SITE}#here">b</a>
    <a href="${url('docs/b/index.html')}#missing">c</a>`;
  reports(
    await run(t, {
      ...nested({
        'index.html': '<h2 id="here">Here</h2>',
        'docs/a/index.html': body,
        'docs/b/index.html': '<h2 id="present">Present</h2>',
      }),
    }),
    /^docs\/a\/index\.html: <a href> ".*\/docs\/b\/#missing" has no matching id in docs\/b\/index\.html$/,
  );
});

test('rule 13 fails on a page with no canonical link or share metadata', async (t) => {
  const blank = '<meta property="og:title" content=" ">';
  const html = page('', '', { address: '' }).replace(share, blank);
  reports(
    await run(t, { 'index.html': html }),
    /^index\.html: no canonical link$/,
    /^index\.html: no og:url$/,
    /^index\.html: no og:title$/,
    /^index\.html: no og:description$/,
    /^index\.html: no og:site_name$/,
    /^index\.html: no og:image:width$/,
    /^index\.html: no og:image:height$/,
    /^index\.html: no og:image:alt$/,
    /^index\.html: no twitter:image:alt$/,
  );
});

test('rule 13 fails on the address of another page', async (t) => {
  const file = 'docs/a/index.html';
  const wrong = canonical(url(file) + 'index.html') + ogUrl(SITE);
  reports(
    await run(t, {
      [file]: page('', '', { file, address: wrong }),
      'sitemap.xml': sitemap('index.html', file),
    }),
    /^docs\/a\/index\.html: canonical link ".*a\/index\.html" must be ".*\/docs\/a\/"$/,
    /^docs\/a\/index\.html: og:url ".*\/serv\/" must be ".*\/docs\/a\/"$/,
  );
});

test('rule 13 fails on a title or a description two pages share', async (t) => {
  const pages = nested({ 'docs/a/index.html': '', 'docs/b/index.html': '' });
  const sameDescription = pages['docs/b/index.html'].replace(
    'What docs/b/index.html is about.',
    'What index.html is about.',
  );
  reports(
    await run(t, { ...pages, 'docs/b/index.html': sameDescription }),
    /^index\.html: same meta description as docs\/b\/index\.html$/,
  );
  const titled = pages['docs/b/index.html'].replace(
    'serv: docs/b/index.html',
    'serv: docs/a/index.html',
  );
  reports(
    await run(t, { ...pages, 'docs/b/index.html': titled }),
    /^docs\/b\/index\.html: same <title> as docs\/a\/index\.html$/,
  );
});

test('rule 13 passes on pages at their own addresses, and skips 404.html', async (t) => {
  reports(
    await run(t, {
      ...nested({ 'docs/index.html': '', 'docs/a/index.html': '', 'about.html': '' }),
      '404.html': notFound(),
    }),
  );
});

test('rule 14 fails on a sitemap that misses a page', async (t) => {
  reports(
    await run(t, {
      ...nested({ 'docs/a/index.html': '', 'docs/b/index.html': '' }),
      'sitemap.xml': sitemap('index.html', 'docs/a/index.html'),
    }),
    /^sitemap\.xml: ".*\/docs\/b\/" is missing$/,
  );
});

test('rule 14 fails on an address that is no page, and on one listed twice', async (t) => {
  const listed = ['index.html', 'docs/a/index.html', 'docs/a/index.html', '404.html'];
  reports(
    await run(t, {
      ...nested({ 'docs/a/index.html': '' }),
      '404.html': notFound(),
      'sitemap.xml': sitemap(...listed),
    }),
    /^sitemap\.xml: ".*\/docs\/a\/" is listed twice$/,
    /^sitemap\.xml: ".*404\.html" is not the address of a page$/,
  );
});

test('rule 14 fails on pages under docs/ with no sitemap', async (t) => {
  const file = 'docs/a/index.html';
  reports(await run(t, { [file]: page('', '', { file }) }), /^sitemap\.xml: missing$/);
});

test('rule 14 checks a sitemap even without docs pages, and ignores its comments', async (t) => {
  const xml = sitemap('index.html').replace('</urlset>', '<!-- <loc>old</loc> --></urlset>');
  reports(await run(t, { 'sitemap.xml': xml }));
  reports(await run(t, { 'sitemap.xml': sitemap() }), /^sitemap\.xml: ".*\/serv\/" is missing$/);
});

test('rule 14 fails on a lastmod that is not a day', async (t) => {
  const dated = (date) =>
    sitemap('index.html').replace('</loc>', `</loc><lastmod>${date}</lastmod>`);
  reports(await run(t, { 'sitemap.xml': dated('2026-02-28') }));
  for (const date of ['yesterday', '2026-02-30', '2026-13-01', '2026-02-28T10:00', '']) {
    reports(
      await run(t, { 'sitemap.xml': dated(date) }),
      /^sitemap\.xml: ".*" is not a YYYY-MM-DD date$/,
    );
  }
});

test('rule 15 fails on guides the manifest and docs/ disagree on', async (t) => {
  const repo = { 'docs/a.md': '', 'docs/b.md': '', 'docs/new.md': '' };
  const file = 'docs/a/index.html';
  reports(
    await run(
      t,
      { ...nested({ [file]: '' }), 'llms.txt': llms('a', 'b') },
      repo,
      manifest(['a.md', 'b.md'], ['a.md', 'gone.md']),
    ),
    /^docs\/new\.md: not in site\/docs-manifest\.mjs; add it to a group or to "excluded"$/,
    /^docs\/a\.md: both a guide and excluded/,
    /^docs\/gone\.md: named by site\/docs-manifest\.mjs but missing$/,
    /^docs\/b\.md: the build has no docs\/b\/index\.html$/,
  );
});

test('rule 15 passes when every file in docs/ is a guide with a page, or excluded', async (t) => {
  const repo = { 'docs/a.md': '', 'docs/releasing.md': '', 'docs/design/plan.md': '' };
  const guides = manifest(['a.md'], ['releasing.md']);
  const dist = { ...nested({ 'docs/a/index.html': '' }), 'llms.txt': llms('a') };
  reports(await run(t, dist, repo, guides));
});

test('rule 16 fails on JSON-LD that is missing, broken or about another page', async (t) => {
  const context = { '@context': 'https://schema.org' };
  const graph = (...nodes) => jsonLd({ ...context, '@graph': nodes });
  const trail = (...items) => ({
    '@type': 'BreadcrumbList',
    itemListElement: items.map((item) => ({ '@type': 'ListItem', item })),
  });
  const article = { '@type': 'TechArticle', url: SITE };
  for (const [data, ...patterns] of [
    ['', /^index\.html: JSON-LD is missing$/],
    ['<script type="application/ld+json">{</script>', /^index\.html: JSON-LD does not parse: /],
    [jsonLd(article), /JSON-LD has no "@context"/],
    [jsonLd({ ...context, url: SITE }), /JSON-LD has an item with no "@type"$/],
    [described(`${SITE}docs/`), /JSON-LD WebPage url ".*\/docs\/" must be ".*\/serv\/"$/],
    [graph({ '@type': 'TechArticle' }), /JSON-LD TechArticle url undefined must be/],
    [graph(trail(SITE, `${SITE}docs/`)), /JSON-LD breadcrumbs must end at ".*\/serv\/"$/],
    [graph(trail(`${SITE}gone/`, SITE)), /JSON-LD breadcrumb ".*gone\/" is not a page$/],
    [graph({ ...article, image: `${SITE}media/gone.png` }), /JSON-LD image .* has no file/],
  ]) {
    reports(await run(t, { 'index.html': page('', '', { data }) }), ...patterns);
  }
  const good = graph(trail(SITE), { ...article, image: `${SITE}a.png` });
  reports(await run(t, { 'index.html': page('', '', { data: good }), 'a.png': '' }));
});

test('rule 4 reads JSON-LD as text, not as a script', async (t) => {
  const data = described(SITE).replace('"WebPage"', '"WebPage","name":"Proxy a WebSocket"');
  reports(await run(t, { 'index.html': page('', '', { data }) }));
});

test('rule 17 fails on an llms.txt that is missing or lists the wrong guides', async (t) => {
  const repo = { 'docs/a.md': '', 'docs/b.md': '' };
  const dist = nested({ 'docs/a/index.html': '', 'docs/b/index.html': '' });
  const guides = manifest(['a.md', 'b.md']);
  reports(await run(t, dist, repo, guides), /^llms\.txt: missing$/);
  reports(
    await run(t, { ...dist, 'llms.txt': llms('a', 'a', 'c') }, repo, guides),
    /^llms\.txt: ".*\/docs\/a\/" is listed twice$/,
    /^llms\.txt: ".*\/docs\/c\/" is not the address of a guide$/,
    /^llms\.txt: ".*\/docs\/b\/" is missing$/,
  );
  reports(
    await run(t, { ...dist, 'llms.txt': llms('a', 'b').replace('> ', '') }, repo, guides),
    /^llms\.txt: must start with a "# " heading and a "> " summary$/,
  );
  reports(await run(t, { ...dist, 'llms.txt': llms('a', 'b') }, repo, guides));
});

test('the CLI checks site/dist from any directory', async (t) => {
  const root = await temp(t);
  const scripts = path.join(root, 'site/scripts');
  await fs.mkdir(scripts, { recursive: true });
  for (const name of ['build.mjs', 'check.mjs', 'docs-pages.mjs']) {
    await fs.copyFile(path.join(import.meta.dirname, name), path.join(scripts, name));
  }
  await write(root, { 'site/docs-manifest.mjs': 'export default { groups: [], excluded: [] };' });
  const script = path.join(scripts, 'check.mjs');
  const options = { cwd: os.tmpdir(), encoding: 'utf8' };

  const missing = spawnSync(process.execPath, [script], options);
  assert.equal(missing.status, 1);
  assert.match(missing.stdout, /^index\.html: missing$/m);

  await write(root, { 'site/dist/index.html': page() });
  assert.match(execFileSync(process.execPath, [script], options), /passes every check/);
});
