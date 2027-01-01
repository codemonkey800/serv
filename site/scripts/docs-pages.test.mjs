import assert from 'node:assert/strict';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import manifest from '../docs-manifest.mjs';
import { build } from './build.mjs';
import { check } from './check.mjs';
import { manifestProblems, renderDocs } from './docs-pages.mjs';

const SITE = 'https://codemonkey800.github.io/serv/';
const SYMBOLS = ['i-copy', 'i-check', 'i-chd', 'i-monitor', 'i-sun', 'i-moon'];

// The parts of the landing page the docs pages copy.
const LANDING = `<head><script>
    try { localStorage.getItem('serv-site-theme'); } catch {}
  </script></head>
<svg class="symbols">${SYMBOLS.map((id) => `<symbol id="${id}"><path/></symbol>`).join('')}</svg>
<header><svg class="logo"><rect/></svg></header>
<footer><a href="https://github.com/codemonkey800/serv">GitHub</a></footer>`;

const guides = {
  'one.md': '# One `thing`\n\n## First\n\n[Two](two.md#only)\n\n## Second\n',
  'two.md': '# Two & more\n\n## Only\n',
  'left-out.md': '# Left out\n',
};

const fixtureManifest = () => ({
  summary: 'A file server.',
  home: { title: 'Docs home', description: 'Every guide.' },
  groups: [
    {
      title: 'Use it',
      guides: [{ file: 'one.md', title: 'The "first" guide', description: 'Pass `--one`.' }],
    },
    { title: 'Run it', guides: [{ file: 'two.md', title: 'Second', description: 'Two.' }] },
  ],
  excluded: [{ file: 'left-out.md', reason: 'Not for the site.' }],
});

async function write(root, files) {
  for (const [name, content] of Object.entries(files)) {
    const target = path.join(root, name);
    await fs.mkdir(path.dirname(target), { recursive: true });
    await fs.writeFile(target, content);
  }
}

async function temporary(t) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'serv-pages-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  return root;
}

async function fixture(t, { docs = guides, landing = LANDING } = {}) {
  const root = await temporary(t);
  await write(root, { 'src/index.html': landing, 'images/social-preview.png': 'png' });
  await write(path.join(root, 'docs'), docs);
  return {
    srcDir: path.join(root, 'src'),
    imagesDir: path.join(root, 'images'),
    docsDir: path.join(root, 'docs'),
    outDir: path.join(root, 'dist'),
    manifest: fixtureManifest(),
  };
}

async function pages(t, options = {}) {
  const rendered = await renderDocs({ ...(await fixture(t)), ...options });
  const byPath = Object.fromEntries(rendered.pages.map((page) => [page.path, page.html]));
  return {
    ...rendered,
    home: byPath['docs/index.html'],
    one: byPath['docs/one/index.html'],
    two: byPath['docs/two/index.html'],
  };
}

const graphOf = (html) => {
  const blocks = [...html.matchAll(/<script type="application\/ld\+json">(.*?)<\/script>/gs)];
  assert.equal(blocks.length, 1);
  return JSON.parse(blocks[0][1]);
};

const count = (html, text) => html.split(text).length - 1;

test('builds the docs home and a page for each guide, in manifest order', async (t) => {
  const { pages: built, media } = await pages(t);
  assert.deepEqual(
    built.map((page) => page.path),
    ['docs/index.html', 'docs/one/index.html', 'docs/two/index.html'],
  );
  assert.deepEqual(media, ['social-preview.png']);
});

test('preloads the fonts, so that the text does not move when they arrive', async (t) => {
  const { home, one } = await pages(t);
  const styles = await fs.readFile(path.join(import.meta.dirname, '../src/styles.css'), 'utf8');
  const fonts = [...styles.matchAll(/url\("(fonts\/[^"]+)"\)/g)].map(([, font]) => font);
  assert.equal(fonts.length, 2);
  for (const font of fonts) {
    const link = (root) =>
      `<link rel="preload" href="${root}${font}" as="font" type="font/woff2" crossorigin>`;
    assert.ok(home.includes(link('../')), font);
    assert.ok(one.includes(link('../../')), font);
  }
});

test('keeps every URL relative to the depth of its page', async (t) => {
  const { home, one } = await pages(t);
  for (const asset of ['styles.css', 'docs.css', 'favicon.svg']) {
    assert.ok(home.includes(`href="../${asset}"`), asset);
    assert.ok(one.includes(`href="../../${asset}"`), asset);
  }
  assert.ok(home.includes('<script src="../docs.js" defer></script>'));
  assert.ok(one.includes('<script src="../../docs.js" defer></script>'));
  assert.ok(home.includes('href="../#features"'));
  assert.ok(one.includes('href="../../#features"'));
  assert.ok(home.includes('<a href="one/">The &quot;first&quot; guide</a>'));
  assert.ok(one.includes('<a href="../two/">Two &amp; more</a>'));
  assert.ok(one.includes('<a href="../">Docs home</a>'));
  assert.ok(one.includes('<a href="../two/#only">Two</a>'));
});

test('marks the current guide and the Docs link in both navigations', async (t) => {
  const { home, one } = await pages(t);
  assert.equal(count(one, '<a href="../one/" aria-current="page">One thing</a>'), 2);
  assert.equal(count(one, 'aria-current="page"'), 2);
  assert.ok(one.includes('<a href="../" aria-current="true">Docs</a>'));
  assert.ok(home.includes('<a href="./" aria-current="page">Docs</a>'));
  assert.ok(home.includes('<a href="./" aria-current="page">Docs home</a>'));
  assert.equal(count(home, 'aria-current'), 2);
});

test('lays out a guide with its title, edit link and contents', async (t) => {
  const { one } = await pages(t);
  assert.match(one, /<main class="guide" id="main" tabindex="-1">\n<h1 id="one-thing">/);
  assert.match(
    one,
    /<\/h1>\n<p class="edit"><a href="https:\/\/github\.com\/codemonkey800\/serv\/edit\/main\/docs\/one\.md">Edit on GitHub<\/a><\/p>/,
  );
  // One beside the guide and one in the sticky row.
  assert.equal(count(one, '<nav class="toc" aria-label="On this page">'), 2);
  assert.equal(count(one, '<li class="l2"><a href="#second">Second</a></li>'), 2);
  assert.ok(one.includes('<details class="d-toc" name="docs-menu">'));
  assert.ok(one.includes('<details class="d-menu" name="docs-menu">'));
  assert.equal(count(one, 'data-theme-toggle'), 2);
  assert.ok(one.includes('<footer><a href="https://github.com/codemonkey800/serv">GitHub</a>'));
  assert.ok(one.includes("localStorage.getItem('serv-site-theme')"));
  for (const id of SYMBOLS) assert.ok(one.includes(`<symbol id="${id}">`), id);
});

test('gives a guide with a single section no contents', async (t) => {
  const { two } = await pages(t);
  assert.ok(two.includes('<div class="rail"></div>'));
  assert.ok(!two.includes('On this page'));
  assert.ok(!two.includes('d-toc'));
  assert.ok(two.includes('d-menu'));
});

test('lists the guides by group on the docs home, with code in descriptions', async (t) => {
  const { home } = await pages(t);
  assert.ok(home.includes('<h2>Use it</h2>'));
  assert.ok(home.includes('<p>Pass <code class="nb">--one</code>.</p>'));
  assert.ok(home.includes('<a href="../#install">Install serv</a>'));
  assert.ok(!home.includes('docs-grid'));
  assert.ok(!home.includes('d-toc'));
});

test('gives each page its own metadata', async (t) => {
  const { home, one } = await pages(t);
  const address = `${SITE}docs/one/`;
  assert.ok(one.includes('<title>The &quot;first&quot; guide</title>'));
  assert.ok(one.includes('<meta name="description" content="Pass --one.">'));
  assert.ok(one.includes(`<link rel="canonical" href="${address}">`));
  assert.ok(one.includes(`<meta property="og:url" content="${address}">`));
  assert.ok(one.includes('<meta property="og:type" content="article">'));
  assert.ok(one.includes('<meta property="og:title" content="The &quot;first&quot; guide">'));
  assert.ok(one.includes('<meta property="og:description" content="Pass --one.">'));
  assert.ok(one.includes(`<meta property="og:image" content="${SITE}media/social-preview.png">`));
  assert.ok(one.includes('<meta name="twitter:card" content="summary_large_image">'));
  assert.ok(home.includes(`<link rel="canonical" href="${SITE}docs/">`));
  assert.ok(home.includes('<meta property="og:type" content="website">'));
  assert.ok(one.includes('<meta property="og:site_name" content="serv">'));
});

test('describes the social image as it is, the same on the landing page and the docs', async (t) => {
  const { one } = await pages(t);
  const root = path.join(import.meta.dirname, '../..');
  const landing = await fs.readFile(path.join(root, 'site/src/index.html'), 'utf8');
  const png = await fs.readFile(path.join(root, 'docs/images/social-preview.png'));
  const tags = (html) => html.match(/<meta [^>]*"(?:og|twitter):image(?::\w+)?"[^>]*>/g);
  assert.equal(tags(one).length, 6);
  assert.deepEqual(tags(one), tags(landing));
  const size = [png.readUInt32BE(16), png.readUInt32BE(20)];
  assert.ok(one.includes(`<meta property="og:image:width" content="${size[0]}">`));
  assert.ok(one.includes(`<meta property="og:image:height" content="${size[1]}">`));
});

test('describes a guide and the way to it in JSON-LD', async (t) => {
  const { home, one, two } = await pages(t, {
    dateOf: async ([file]) => (file === 'docs/one.md' ? '2026-01-02' : null),
  });
  const crumb = (position, name, item) => ({ '@type': 'ListItem', position, name, item });
  const way = [crumb(1, 'serv', SITE), crumb(2, 'Documentation', `${SITE}docs/`)];
  assert.deepEqual(graphOf(one), {
    '@context': 'https://schema.org',
    '@graph': [
      {
        '@type': 'BreadcrumbList',
        itemListElement: [...way, crumb(3, 'One thing', `${SITE}docs/one/`)],
      },
      {
        '@type': 'TechArticle',
        headline: 'The "first" guide',
        description: 'Pass --one.',
        url: `${SITE}docs/one/`,
        image: `${SITE}media/social-preview.png`,
        dateModified: '2026-01-02',
      },
    ],
  });
  assert.ok(!('dateModified' in graphOf(two)['@graph'][1]));
  assert.deepEqual(graphOf(home)['@graph'], [{ '@type': 'BreadcrumbList', itemListElement: way }]);
});

test('keeps text in JSON-LD from ending its script', async (t) => {
  const manifest = fixtureManifest();
  manifest.groups[0].guides[0].title = 'A </script><!-- title';
  const { one } = await pages(t, { manifest });
  assert.equal(graphOf(one)['@graph'][1].headline, 'A </script><!-- title');
  assert.ok(!one.includes('A </script>'));
});

test('lists the landing page, the docs home and every guide in the sitemap', async (t) => {
  const { sitemap } = await pages(t);
  assert.deepEqual(
    Array.from(sitemap.matchAll(/<loc>(.*)<\/loc>/g), (match) => match[1]),
    [SITE, `${SITE}docs/`, `${SITE}docs/one/`, `${SITE}docs/two/`],
  );
});

test('dates a sitemap entry by its sources, and leaves out a date it does not know', async (t) => {
  const asked = [];
  const { sitemap } = await pages(t, {
    dateOf: async (files) => {
      asked.push(files);
      if (files.includes('docs/two.md') && files.length === 1) return null;
      return `2026-01-0${files.length}`;
    },
  });
  assert.deepEqual(asked, [
    ['docs/one.md'],
    ['docs/two.md'],
    ['site/docs-manifest.mjs', 'docs/one.md', 'docs/two.md'],
    ['site/src/index.html'],
  ]);
  assert.deepEqual(sitemap.match(/<url>.*<\/url>/g), [
    `<url><loc>${SITE}</loc><lastmod>2026-01-01</lastmod></url>`,
    `<url><loc>${SITE}docs/</loc><lastmod>2026-01-03</lastmod></url>`,
    `<url><loc>${SITE}docs/one/</loc><lastmod>2026-01-01</lastmod></url>`,
    `<url><loc>${SITE}docs/two/</loc></url>`,
  ]);
});

test('lists the guides by group in llms.txt', async (t) => {
  const manifest = fixtureManifest();
  manifest.groups[1].guides[0].title = 'Second [draft]';
  const { llms } = await pages(t, { manifest });
  assert.equal(
    llms,
    `# serv

> A file server.

## Use it

- [The "first" guide](${SITE}docs/one/): Pass \`--one\`.

## Run it

- [Second \\[draft\\]](${SITE}docs/two/): Two.
`,
  );
});

test('reports everything wrong in one error', async (t) => {
  const docs = {
    'one.md': '# One\n\n<b>bold</b>\n',
    'two.md': '# Two\n\n```mermaid\nflowchart TD\n  a -->\n```\n',
    'new.md': '# New\n',
  };
  const dirs = await fixture(t, { docs, landing: LANDING.replace('<footer>', '<div>') });
  await assert.rejects(renderDocs(dirs), (error) => {
    assert.equal(error.message, error.errors.join('\n'));
    const expected = [
      /^docs\/new\.md: not in site\/docs-manifest\.mjs/,
      /^docs\/left-out\.md: named by site\/docs-manifest\.mjs but missing$/,
      /index\.html: no <footer>, which the docs pages copy$/,
      /^docs\/one\.md:3: raw HTML "<b>" is not allowed/,
      /^docs\/one\.md:3: raw HTML "<\/b>" is not allowed/,
      /^docs\/two\.md:\d+: diagram 1: /,
    ];
    assert.equal(error.errors.length, expected.length, error.message);
    for (const pattern of expected) {
      assert.ok(error.errors.some((line) => pattern.test(line)), `${pattern}\n${error.message}`);
    }
    return true;
  });
});

test('wants every guide listed once or excluded', async (t) => {
  const { docsDir, manifest } = await fixture(t);
  assert.deepEqual(await manifestProblems({ docsDir, manifest }), []);

  manifest.excluded.push({ file: 'one.md', reason: '' });
  await fs.writeFile(path.join(docsDir, 'new.md'), '# New\n');
  await fs.writeFile(path.join(docsDir, 'notes.txt'), 'not a guide');
  await fs.rm(path.join(docsDir, 'two.md'));
  assert.deepEqual(await manifestProblems({ docsDir, manifest }), [
    'docs/new.md: not in site/docs-manifest.mjs; add it to a group or to "excluded"',
    'docs/one.md: both a guide and excluded in site/docs-manifest.mjs',
    'docs/two.md: named by site/docs-manifest.mjs but missing',
  ]);
});

test('build writes the pages, the sitemap, llms.txt and the media the guides use', async (t) => {
  const docs = { ...guides, 'two.md': '# Two\n\n![A](images/a.png)\n' };
  const dirs = await fixture(t, { docs });
  const png = Buffer.alloc(24);
  png.write('\x89PNG\r\n\x1a\n', 'latin1');
  await fs.writeFile(path.join(dirs.imagesDir, 'a.png'), png);
  const { files } = await build(dirs);
  assert.deepEqual(
    files.map((file) => file.path),
    [
      '.nojekyll',
      'docs/index.html',
      'docs/one/index.html',
      'docs/two/index.html',
      'index.html',
      'llms.txt',
      'media/a.png',
      'media/social-preview.png',
      'sitemap.xml',
    ],
  );
});

test('build writes nothing when a guide fails or a guide image is missing', async (t) => {
  for (const bad of ['<b>x</b>', '![A](images/gone.png)', '[A](images/gone.png)']) {
    const dirs = await fixture(t, { docs: { ...guides, 'two.md': `# Two\n\n${bad}\n` } });
    await assert.rejects(build(dirs), /gone\.png|raw HTML/);
    await assert.rejects(fs.stat(dirs.outDir), { code: 'ENOENT' });
  }
});

test('build refuses an output directory that overlaps the guides', async (t) => {
  const dirs = await fixture(t);
  await assert.rejects(build({ ...dirs, outDir: dirs.docsDir }), /overlaps/);
  assert.equal(await fs.readFile(path.join(dirs.docsDir, 'one.md'), 'utf8'), guides['one.md']);
});

test('the real guides build into a site that passes every check, the same each time', async (t) => {
  const root = await temporary(t);
  const repoRoot = path.join(import.meta.dirname, '../..');
  const site = async (name) => {
    const outDir = path.join(root, name);
    const { files } = await build({
      srcDir: path.join(repoRoot, 'site/src'),
      imagesDir: path.join(repoRoot, 'docs/images'),
      docsDir: path.join(repoRoot, 'docs'),
      outDir,
      manifest,
    });
    return { outDir, files: files.map((file) => file.path) };
  };
  const first = await site('first');
  assert.deepEqual(await check({ distDir: first.outDir, repoRoot }), []);

  const names = manifest.groups
    .flatMap((group) => group.guides)
    .map(({ file }) => file.replace(/\.md$/, ''));
  assert.ok(first.files.includes('docs/index.html'));
  assert.deepEqual(
    first.files.filter((file) => /^docs\/[^/]+\/index\.html$/.test(file)),
    names.map((name) => `docs/${name}/index.html`).sort(),
  );
  const sitemap = await fs.readFile(path.join(first.outDir, 'sitemap.xml'), 'utf8');
  assert.deepEqual(
    Array.from(sitemap.matchAll(/<loc>(.*)<\/loc>/g), (match) => match[1]),
    [SITE, `${SITE}docs/`, ...names.map((name) => `${SITE}docs/${name}/`)],
  );

  const second = await site('second');
  assert.deepEqual(second.files, first.files);
  for (const file of first.files) {
    const [one, two] = await Promise.all(
      [first, second].map(({ outDir }) => fs.readFile(path.join(outDir, file))),
    );
    assert.ok(one.equals(two), `${file} differs between two builds`);
  }
});
