// The docs pages: one for each guide in docs/, the docs home that lists them, sitemap.xml and
// llms.txt. check.mjs imports this file too, so it imports no npm package until it converts a
// guide.
import { promises as fs } from 'node:fs';
import path from 'node:path';
import { SITE_URL } from './build.mjs';

const REPO_URL = 'https://github.com/codemonkey800/serv';
const MANIFEST = 'site/docs-manifest.mjs';
// The landing page's social image, so that a link to a guide has a preview too.
const SOCIAL_IMAGE = 'social-preview.png';
const SOCIAL_SIZE = { width: 1280, height: 640 };
const SOCIAL_ALT =
  'The serv logo and the words “A static file server with a file browser and viewers built in”, beside a folder of photos open in serv.';
const SYMBOLS = ['i-copy', 'i-check', 'i-chd', 'i-monitor', 'i-sun', 'i-moon'];
const HOME_INTRO = 'Guides to using serv, setting it up and running it as a service.';

const guidesOf = (manifest) => manifest.groups.flatMap((group) => group.guides);
const nameOf = (file) => file.replace(/\.md$/, '');

const ENTITIES = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' };
const escape = (text) => text.replace(/[&<>"]/g, (character) => ENTITIES[character]);

// A manifest description marks code with backticks: <meta> takes the text alone, and the docs
// home shows the code.
const plainText = (description) => description.replaceAll('`', '');
const withCode = (description) =>
  description
    .split('`')
    .map((part, i) => {
      if (i % 2 === 0) return escape(part);
      // As in a guide, a short flag or name stays on one line.
      return `<code${part.length <= 24 ? ' class="nb"' : ''}>${escape(part)}</code>`;
    })
    .join('');

const pageUrl = (file) => SITE_URL + file.replace(/index\.html$/, '');

/** A JSON-LD block. With `<` escaped, no text in it can end the <script>. */
const jsonLd = (graph) => {
  const json = JSON.stringify({ '@context': 'https://schema.org', '@graph': graph });
  return `<script type="application/ld+json">${json.replaceAll('<', '\\u003c')}</script>`;
};

/** The way down to a page, from [name, path] pairs that end with the page itself. */
const breadcrumbs = (...trail) => ({
  '@type': 'BreadcrumbList',
  itemListElement: [['serv', 'index.html'], ['Documentation', 'docs/index.html'], ...trail].map(
    ([name, file], i) => ({ '@type': 'ListItem', position: i + 1, name, item: pageUrl(file) }),
  ),
});

const icon = (id, classes = 'ic') =>
  `<svg class="${classes}" aria-hidden="true"><use href="#${id}"/></svg>`;

/**
 * What the manifest and docs/ disagree on, one line each: every docs/*.md is a guide or is
 * excluded, never both, and every file the manifest names exists.
 */
export async function manifestProblems({ docsDir, manifest }) {
  const entries = await fs.readdir(docsDir).catch((error) => {
    if (error.code !== 'ENOENT') throw error;
    return [];
  });
  const files = entries.filter((file) => file.endsWith('.md') && !file.startsWith('.')).sort();
  const published = guidesOf(manifest).map((guide) => guide.file);
  const excluded = manifest.excluded.map((guide) => guide.file);
  const listed = new Set([...published, ...excluded]);

  const problems = [];
  for (const file of files) {
    if (!listed.has(file)) {
      problems.push(`docs/${file}: not in ${MANIFEST}; add it to a group or to "excluded"`);
    }
  }
  for (const file of listed) {
    if (published.includes(file) && excluded.includes(file)) {
      problems.push(`docs/${file}: both a guide and excluded in ${MANIFEST}`);
    }
    if (!files.includes(file)) problems.push(`docs/${file}: named by ${MANIFEST} but missing`);
  }
  return problems;
}

// What a docs page shares with the landing page is read from it, so the two can't drift.
async function landingParts(srcDir, errors) {
  const file = path.join(srcDir, 'index.html');
  const landing = await fs.readFile(file, 'utf8').catch((error) => {
    if (error.code !== 'ENOENT') throw error;
    return '';
  });
  const part = (name, pattern) => {
    const found = pattern.exec(landing)?.[0];
    if (!found) errors.push(`${file}: no ${name}, which the docs pages copy`);
    return found;
  };
  return {
    symbols: SYMBOLS.map((id) =>
      part(`<symbol id="${id}">`, new RegExp(`<symbol id="${id}"[\\s\\S]*?</symbol>`)),
    ),
    logo: part('<svg class="logo">', /<svg class="logo"[\s\S]*?<\/svg>/),
    footer: part('<footer>', /<footer>[\s\S]*?<\/footer>/),
    themeScript: part('theme <script>', /<script>\s*try \{[\s\S]*?<\/script>/),
  };
}

// The guide list, once in the side column and once in Menu.
function guideNav(groups, current, href) {
  const lists = groups.map(({ title, guides }) => {
    const items = guides.map(({ name, label }) => {
      const here = name === current ? ' aria-current="page"' : '';
      return `<li><a href="${href(name)}"${here}>${escape(label)}</a></li>`;
    });
    return `<p class="nav-title">${escape(title)}</p>\n<ul>\n${items.join('\n')}\n</ul>`;
  });
  return `<nav class="guide-nav" aria-label="Guides">\n${lists.join('\n')}\n</nav>`;
}

function contentsNav(toc) {
  const items = toc.map(
    ({ level, id, html }) => `<li class="l${level}"><a href="#${escape(id)}">${html}</a></li>`,
  );
  return `<nav class="toc" aria-label="On this page">\n<ul>\n${items.join('\n')}\n</ul>\n</nav>`;
}

// Above 1080px a docs page shows .hh and the side columns, and below it .docbar. CSS hides the
// other, so each navigation is met once.
function headers({ parts, root, home, contents, guides }) {
  const docsHome = home ? './' : '../';
  const brand = `<a class="brand" href="${root}">${parts.logo}<b>serv</b></a>`;
  const sections = [
    `<a href="${root}#features">Features</a>`,
    `<a href="${root}#compare">Compare</a>`,
    `<a href="${root}#install">Install</a>`,
  ];
  const panel = (classes, label, inner) =>
    `<details class="${classes}" name="docs-menu">\n` +
    `<summary>${label}${icon('i-chd', 'ic chev')}</summary>\n` +
    `<div class="menu">\n${inner}\n</div>\n</details>`;
  const siteLinks = [
    `<a href="${docsHome}"${home ? ' aria-current="page"' : ''}>Docs home</a>`,
    ...sections,
    `<a href="${REPO_URL}">GitHub</a>`,
  ];
  const menu = [
    guides,
    '<div class="menu-site">',
    '<nav class="site-nav" aria-label="Site">',
    '<p class="nav-title">Site</p>',
    `<ul>\n${siteLinks.map((link) => `<li>${link}</li>`).join('\n')}\n</ul>`,
    '</nav>',
    `<button type="button" class="theme-row" data-theme-toggle hidden><span>Theme: System</span>${icon('i-monitor')}</button>`,
    '</div>',
  ].join('\n');

  return [
    '<header class="hh">',
    '<div class="bar">',
    brand,
    '<nav class="nav-wide" aria-label="Primary">',
    ...sections,
    `<a href="${docsHome}" aria-current="${home ? 'page' : 'true'}">Docs</a>`,
    '</nav>',
    `<a class="gh" href="${REPO_URL}">GitHub</a>`,
    `<button type="button" class="icobtn" data-theme-toggle aria-label="Theme: system" hidden>${icon('i-monitor')}</button>`,
    '</div>',
    '</header>',
    '<header class="docbar">',
    brand,
    ...(contents ? [panel('d-toc', 'On this page', contents)] : []),
    panel('d-menu', 'Menu', menu),
    '</header>',
  ].join('\n');
}

// A whole page. `root` leads from it to the site's root, so every URL stays relative.
function shell({ parts, root, path: file, type, title, description, header, body, data }) {
  const url = pageUrl(file);
  const image = `${SITE_URL}media/${SOCIAL_IMAGE}`;
  const heading = escape(title);
  const summary = escape(description);
  // A guide is mostly text, so a font that arrives after the first paint moves all of it.
  const fonts = ['geist', 'geist-mono']
    .map(
      (font) =>
        `<link rel="preload" href="${root}fonts/${font}-latin-wght-normal.woff2" as="font" type="font/woff2" crossorigin>`,
    )
    .join('\n  ');
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>${heading}</title>
  <meta name="description" content="${summary}">
  <meta name="color-scheme" content="light dark">
  <meta name="theme-color" media="(prefers-color-scheme: light)" content="#ffffff">
  <meta name="theme-color" media="(prefers-color-scheme: dark)" content="#0a0d14">
  <link rel="canonical" href="${url}">
  <meta property="og:site_name" content="serv">
  <meta property="og:type" content="${type}">
  <meta property="og:title" content="${heading}">
  <meta property="og:description" content="${summary}">
  <meta property="og:url" content="${url}">
  <meta property="og:image" content="${image}">
  <meta property="og:image:width" content="${SOCIAL_SIZE.width}">
  <meta property="og:image:height" content="${SOCIAL_SIZE.height}">
  <meta property="og:image:alt" content="${escape(SOCIAL_ALT)}">
  <meta name="twitter:card" content="summary_large_image">
  <meta name="twitter:title" content="${heading}">
  <meta name="twitter:description" content="${summary}">
  <meta name="twitter:image" content="${image}">
  <meta name="twitter:image:alt" content="${escape(SOCIAL_ALT)}">
  <link rel="icon" href="${root}favicon.svg" type="image/svg+xml">
  ${parts.themeScript}
  ${jsonLd(data)}
  ${fonts}
  <link rel="stylesheet" href="${root}styles.css">
  <link rel="stylesheet" href="${root}docs.css">
  <script src="${root}docs.js" defer></script>
</head>
<body>
<a class="skip" href="#main">Skip to content</a>
<p class="vh" id="copy-status" role="status" aria-live="polite"></p>
<svg width="0" height="0" class="symbols" aria-hidden="true">
${parts.symbols.join('\n')}
</svg>
${header}
${body}
${parts.footer}
</body>
</html>
`;
}

function guidePage(guide, { parts, groups }) {
  const { name, label, title, description, html, toc, modified } = guide;
  const root = '../../';
  const guides = guideNav(groups, name, (other) => `../${other}/`);
  // A list of one section, or none, is no help in finding one's way.
  const contents = toc.length > 1 ? contentsNav(toc) : '';
  const edit =
    `<p class="edit"><a href="${REPO_URL}/edit/main/docs/${name}.md">Edit on GitHub</a></p>`;
  const body = [
    '<div class="docs-grid">',
    `<div class="rail">\n${guides}\n</div>`,
    '<main class="guide" id="main" tabindex="-1">',
    // The converted guide starts with its <h1>, and the link goes under it.
    html.replace('</h1>', () => `</h1>\n${edit}`).trimEnd(),
    '</main>',
    contents
      ? `<div class="rail">\n<p class="nav-title">On this page</p>\n${contents}\n</div>`
      : '<div class="rail"></div>',
    '</div>',
  ].join('\n');
  const path = `docs/${name}/index.html`;
  const article = {
    '@type': 'TechArticle',
    headline: title,
    description: plainText(description),
    url: pageUrl(path),
    image: `${SITE_URL}media/${SOCIAL_IMAGE}`,
    ...(modified ? { dateModified: modified } : {}),
  };
  return {
    path,
    modified,
    html: shell({
      parts,
      root,
      path,
      type: 'article',
      title,
      description: plainText(description),
      header: headers({ parts, root, home: false, contents, guides }),
      body,
      data: [breadcrumbs([label, path]), article],
    }),
  };
}

function homePage(manifest, { parts, groups, modified }) {
  const root = '../';
  const sections = groups.map(({ title, guides }) => {
    const items = guides.map(
      ({ name, title, description }) =>
        `<li><a href="${name}/">${escape(title)}</a><p>${withCode(description)}</p></li>`,
    );
    return [
      '<section class="band side docgroup">',
      `<h2>${escape(title)}</h2>`,
      `<ul class="hair">\n${items.join('\n')}\n</ul>`,
      '</section>',
    ].join('\n');
  });
  const body = [
    '<main id="main" tabindex="-1">',
    '<div class="docs-hero">',
    '<h1>Documentation</h1>',
    `<p class="sub">${HOME_INTRO} New here? <a href="${root}#install">Install serv</a> first.</p>`,
    '</div>',
    ...sections,
    '</main>',
  ].join('\n');
  const path = 'docs/index.html';
  const guides = guideNav(groups, null, (name) => `${name}/`);
  return {
    path,
    modified,
    html: shell({
      parts,
      root,
      path,
      type: 'website',
      title: manifest.home.title,
      description: plainText(manifest.home.description),
      header: headers({ parts, root, home: true, contents: '', guides }),
      body,
      data: [breadcrumbs()],
    }),
  };
}

// A page with no known date gets no <lastmod>: search engines stop trusting wrong ones.
function sitemapXml(pages) {
  const entries = pages.map(({ path: file, modified }) => {
    const lastmod = modified ? `<lastmod>${modified}</lastmod>` : '';
    return `  <url><loc>${pageUrl(file)}</loc>${lastmod}</url>`;
  });
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
    ...entries,
    '</urlset>',
    '',
  ].join('\n');
}

// The guides as a list for language models, in the format of https://llmstxt.org.
function llmsTxt(manifest) {
  const sections = manifest.groups.map(({ title, guides }) => {
    const items = guides.map(({ file, title, description }) => {
      const label = title.replace(/[\\[\]]/g, '\\$&');
      return `- [${label}](${pageUrl(`docs/${nameOf(file)}/index.html`)}): ${description}`;
    });
    return `## ${title}\n\n${items.join('\n')}\n`;
  });
  return [`# serv\n`, `> ${manifest.summary}\n`, ...sections].join('\n');
}

/**
 * Renders every page of the docs: `pages` as `{ path, html }`, the docs home first, the `media`
 * names they use from docs/images, and the text of sitemap.xml and llms.txt. `dateOf` gives the
 * day (YYYY-MM-DD) that any of a list of files, relative to the repository, last changed, or null
 * when that isn't known. Throws an Error that lists everything wrong, in `errors` and one line
 * each in its message.
 */
export async function renderDocs({
  docsDir,
  imagesDir,
  srcDir,
  manifest,
  dateOf = async () => null,
}) {
  const { DocsError, renderGuide } = await import('./docs-markdown.mjs');
  const errors = await manifestProblems({ docsDir, manifest });
  const parts = await landingParts(srcDir, errors);

  const names = guidesOf(manifest).map((guide) => nameOf(guide.file));
  const media = new Set([SOCIAL_IMAGE]);
  const groups = [];
  for (const group of manifest.groups) {
    const guides = [];
    // One at a time: Mermaid keeps its state between diagrams.
    for (const guide of group.guides) {
      const name = nameOf(guide.file);
      let source;
      try {
        source = await fs.readFile(path.join(docsDir, guide.file), 'utf8');
      } catch (error) {
        if (error.code !== 'ENOENT') throw error;
        continue; // manifestProblems has it.
      }
      try {
        const page = await renderGuide({ name, source, guides: names, imagesDir });
        for (const file of page.media) media.add(file);
        const modified = await dateOf([`docs/${guide.file}`]);
        guides.push({
          ...guide,
          name,
          label: page.h1,
          html: page.html,
          toc: page.toc,
          modified,
        });
      } catch (error) {
        if (!(error instanceof DocsError)) throw error;
        errors.push(...error.errors);
      }
    }
    groups.push({ title: group.title, guides });
  }
  if (errors.length > 0) {
    throw Object.assign(new Error(errors.join('\n')), { errors });
  }

  // The docs home shows the titles and descriptions in the manifest and the guides' headings.
  const guideFiles = guidesOf(manifest).map((guide) => `docs/${guide.file}`);
  const modified = await dateOf([MANIFEST, ...guideFiles]);
  const landing = { path: 'index.html', modified: await dateOf(['site/src/index.html']) };
  const context = { parts, groups, modified };
  const pages = [
    homePage(manifest, context),
    ...groups.flatMap((group) => group.guides.map((guide) => guidePage(guide, context))),
  ];
  return {
    pages,
    media: [...media].sort(),
    sitemap: sitemapXml([landing, ...pages]),
    llms: llmsTxt(manifest),
  };
}
