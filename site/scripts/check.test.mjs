import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { check } from './check.mjs';

const SITE = 'https://codemonkey800.github.io/serv/';
const REPO = 'https://github.com/codemonkey800/serv';

const page = (body = '', head = '') => `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="description" content="A file server you can look at.">
  <title>serv</title>
  ${head}
</head>
<body><h1>serv</h1>${body}</body>
</html>`;

const image = (src, extra = '') => `<img src="${src}" alt="" width="1" height="1" ${extra}>`;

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
async function run(t, dist, repo = {}) {
  const root = await temp(t);
  const distDir = path.join(root, 'dist');
  const repoRoot = path.join(root, 'repo');
  await fs.mkdir(repoRoot);
  await write(distDir, { 'index.html': page(), ...dist });
  await write(repoRoot, repo);
  return check({ distDir, repoRoot });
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
  const html = '<html><head><meta name="description" content=""></head><body><svg><title>icon';
  reports(
    await run(t, { 'index.html': `${html}</title></svg><h1>a</h1><h1>b</h1></body></html>` }),
    /^index\.html: <html> has no lang$/,
    /^index\.html: no <title>$/,
    /^index\.html: no meta description$/,
    /^index\.html: no meta viewport$/,
    /^index\.html: expected exactly one <h1>, found 2$/,
  );
});

test('rule 1 fails when index.html is missing', async (t) => {
  const root = await temp(t);
  const problems = await check({ distDir: path.join(root, 'dist'), repoRoot: root });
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
      'docs/index.html': '<a href="../index.html">up</a>',
      'my shot.png': '',
      'css/styles.css': 'p { background: url(../my%20shot.png), url(data:image/png;base64,AA) }',
    }),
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
      '404.html': '<a href="/serv/">home</a>',
    }),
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
    await run(t, { 'index.html': page(body, head) }),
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

test('rule 8 fails on repository links to missing paths', async (t) => {
  const body = `<a href="${REPO}/blob/main/docs/gone.md">a</a>
    <a href="${REPO}/tree/main/gone">b</a>`;
  reports(
    await run(t, { 'index.html': page(body) }),
    /^index\.html: link ".*docs\/gone\.md" names no file/,
    /^index\.html: link ".*tree\/main\/gone" names no file/,
  );
});

test('rule 8 passes on repository links to existing paths', async (t) => {
  const body = `<a href="${REPO}">repo</a><a href="${REPO}/blob/main/docs/api.md?plain=1#x">a</a>
    <a href="${REPO}/tree/main/docs/">b</a><a href="${REPO}/releases/latest">c</a>`;
  reports(await run(t, { 'index.html': page(body) }, { 'docs/api.md': '' }));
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

test('rule 11 fails on 404.html URLs outside /serv/ or unresolved', async (t) => {
  const html = `<link rel="stylesheet" href="styles.css"><a href="/">home</a>
    <img src="/serv/gone.png" alt="" width="1" height="1">`;
  reports(
    await run(t, { '404.html': html, 'styles.css': '' }),
    /^404\.html: <link href> "styles\.css" must start with \/serv\/$/,
    /^404\.html: <a href> "\/" must start with \/serv\/$/,
    /^404\.html: <img src> "\/serv\/gone\.png" does not resolve to a file$/,
  );
});

test('rule 11 passes on /serv/ URLs, anchors and external links', async (t) => {
  const html = `<link rel="stylesheet" href="/serv/styles.css"><a href="/serv/">home</a>
    <a href="/serv/#install">install</a><a href="#main" id="main">skip</a><a href="${REPO}">x</a>`;
  reports(await run(t, { '404.html': html, 'styles.css': '' }));
});

test('the CLI checks site/dist from any directory', async (t) => {
  const root = await temp(t);
  const scripts = path.join(root, 'site/scripts');
  await fs.mkdir(scripts, { recursive: true });
  for (const name of ['build.mjs', 'check.mjs']) {
    await fs.copyFile(path.join(import.meta.dirname, name), path.join(scripts, name));
  }
  const script = path.join(scripts, 'check.mjs');
  const options = { cwd: os.tmpdir(), encoding: 'utf8' };

  const missing = spawnSync(process.execPath, [script], options);
  assert.equal(missing.status, 1);
  assert.match(missing.stdout, /^index\.html: missing$/m);

  await write(root, { 'site/dist/index.html': page() });
  assert.match(execFileSync(process.execPath, [script], options), /passes every check/);
});
