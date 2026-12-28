import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import manifest from '../docs-manifest.mjs';
import { DocsError, imageSize, renderGuide, slugify } from './docs-markdown.mjs';

const BLOB = 'https://github.com/codemonkey800/serv/blob/main/';

function png(width, height, bytes = 24) {
  const buffer = Buffer.alloc(bytes);
  buffer.write('\x89PNG\r\n\x1a\n', 'latin1');
  buffer.writeUInt32BE(13, 8);
  buffer.write('IHDR', 12);
  buffer.writeUInt32BE(width, 16);
  buffer.writeUInt32BE(height, 20);
  return buffer;
}

// An APP0 segment, then a progressive frame header.
function jpeg(width, height) {
  const buffer = Buffer.from('ffd8ffe000040000ffc2001108000000000301220002110103110100', 'hex');
  buffer.writeUInt16BE(height, 13);
  buffer.writeUInt16BE(width, 15);
  return buffer;
}

function webp(kind, width, height, { animated = false, bytes = 30 } = {}) {
  const buffer = Buffer.alloc(bytes);
  buffer.write('RIFF', 0);
  buffer.write('WEBP', 8);
  buffer.write(kind, 12);
  if (kind === 'VP8 ') {
    buffer.writeUInt16LE(width, 26);
    buffer.writeUInt16LE(height, 28);
  } else if (kind === 'VP8L') {
    buffer[20] = 0x2f;
    buffer.writeUInt32LE((width - 1) | ((height - 1) << 14), 21);
  } else {
    buffer[20] = animated ? 0x02 : 0;
    buffer.writeUIntLE(width - 1, 24, 3);
    buffer.writeUIntLE(height - 1, 27, 3);
  }
  return buffer;
}

async function temporary(t) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'serv-docs-'));
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  return dir;
}

async function imagesDir(t, files) {
  const dir = await temporary(t);
  for (const [name, content] of Object.entries(files)) {
    await fs.writeFile(path.join(dir, name), content);
  }
  return dir;
}

const render = (markdown, options = {}) =>
  renderGuide({
    name: 'one',
    source: `# One\n\n${markdown}`,
    guides: ['one', 'two'],
    imagesDir: path.join(os.tmpdir(), 'serv-docs-no-images'),
    ...options,
  });

/** The problems of a guide that must not convert. Its own text starts on line 3. */
async function problems(markdown, options) {
  try {
    await render(markdown, options);
  } catch (error) {
    assert.ok(error instanceof DocsError, error.stack);
    assert.equal(error.message, error.errors.join('\n'));
    return error.errors;
  }
  return assert.fail(`converted: ${markdown}`);
}

const hrefs = (html) => [...html.matchAll(/<a href="([^"]*)"/g)].map((match) => match[1]);
const ids = (html) => [...html.matchAll(/<h[1-6] id="([^"]*)"/g)].map((match) => match[1]);

test('slugs headings as GitHub and the web UI do', () => {
  assert.equal(slugify('Hello, World!'), 'hello-world');
  assert.equal(slugify('API: v2.0 (beta)'), 'api-v20-beta');
  assert.equal(slugify('Ünïcode héading'), 'ünïcode-héading');
});

test('gives headings their ids from the text, code included', async () => {
  const { html } = await render(
    "## Choosing what's allowed\n\n## `PUT` on a file's own path\n\n## nginx with `auth_basic`",
  );
  assert.deepEqual(ids(html), [
    'one',
    'choosing-whats-allowed',
    'put-on-a-files-own-path',
    'nginx-with-auth_basic',
  ]);
});

test('numbers repeated headings, counting the # heading', async () => {
  const { html } = await render('## nginx\n\n### nginx\n\n### nginx\n\n## One');
  assert.deepEqual(ids(html), ['one', 'nginx', 'nginx-1', 'nginx-2', 'one-1']);
});

test('gives every heading but the # one a permalink', async () => {
  const { html, h1 } = await render('## Two words\n\n###### Six');
  assert.ok(html.startsWith('<h1 id="one">One</h1>\n'), html);
  assert.equal(h1, 'One');
  assert.equal(html.match(/<div class="hd">/g).length, 2);
  assert.match(
    html,
    /<a class="anchor" href="#two-words"><span class="vh">Link to “Two words”<\/span> <span aria-hidden="true">#<\/span><\/a><\/div>/,
  );
});

test('lists h2 to h6 for the contents, without their links', async () => {
  const { toc } = await render('## A [linked](two.md) `--flag`\n\n### B\n\n###### C');
  assert.deepEqual(toc, [
    { level: 2, id: 'a-linked---flag', html: 'A linked <code class="nb">--flag</code>' },
    { level: 3, id: 'b', html: 'B' },
    { level: 6, id: 'c', html: 'C' },
  ]);
});

test('wants exactly one # heading, first', async () => {
  const guide = (source) => ({ name: 'one', source, guides: [], imagesDir: '.' });
  await assert.rejects(renderGuide(guide('text')), /docs\/one\.md:1: no "#" heading/);
  await assert.rejects(renderGuide(guide('text\n\n# One')), /docs\/one\.md:1: .*must come first/);
  assert.deepEqual(await problems('# Again'), ['docs/one.md:3: a second "#" heading']);
});

test('drops the hand-written Contents list and keeps what it listed', async () => {
  const { html, toc } = await render(
    '## Contents\n\n- [A](#a)\n  - [B](#b)\n\n## A\n\n### B\n\n- kept',
  );
  assert.doesNotMatch(html, /Contents|href="#a">A</);
  assert.match(html, /<li>kept<\/li>/);
  assert.deepEqual(
    toc.map((entry) => entry.id),
    ['a', 'b'],
  );
});

test('wants a list after a Contents heading', async () => {
  assert.deepEqual(await problems('## Contents\n\nProse.'), [
    'docs/one.md:3: a "Contents" heading must be followed by its list',
  ]);
});

test('points links at the site, or at GitHub for what the site does not publish', async () => {
  const cases = [
    ['https://example.com/a?b=1#c', 'https://example.com/a?b=1#c'],
    ['#section', '#section'],
    ['two.md', '../two/'],
    ['two.md#section', '../two/#section'],
    ['./two.md', '../two/'],
    ['../docs/two.md', '../two/'],
    ['one.md#section', '#section'],
    ['one.md', '../one/'],
    ['images/shot.png', '../../media/shot.png'],
    ['releasing.md', `${BLOB}docs/releasing.md`],
    ['releasing.md#tokens', `${BLOB}docs/releasing.md#tokens`],
    ['../README.md', `${BLOB}README.md`],
    ['../packaging/systemd/serv@.service', `${BLOB}packaging/systemd/serv@.service`],
  ];
  for (const [from, to] of cases) {
    const { html } = await render(`[x](${from})`);
    assert.deepEqual(hrefs(html), [to], from);
  }
  assert.deepEqual((await render('[x](images/shot.png)')).media, ['shot.png']);
});

test('refuses any scheme but https, with the line', async () => {
  const links = ['http://localhost:8080', 'mailto:a@example.com', 'javascript:alert(1)', '//host'];
  for (const link of links) {
    const [problem, ...rest] = await problems(`text\n[x](${link})`);
    assert.match(problem, /^docs\/one\.md:4: .*only https: links are allowed/, link);
    assert.deepEqual(rest, []);
  }
  assert.match((await problems('<http://localhost>'))[0], /:3: .*only https:/);
});

test('refuses a link that leaves the repository', async () => {
  for (const link of ['../../elsewhere.md', '/README.md']) {
    assert.match((await problems(`[x](${link})`))[0], /:3: .* leaves the repository/);
  }
});

test('reports every problem of a guide at once', async () => {
  const errors = await problems('[x](http://a)\n\n| h |\n| - |\n| <br> |');
  assert.deepEqual(
    errors.map((error) => error.split(': ')[0]),
    ['docs/one.md:3', 'docs/one.md:7'],
  );
});

test('turns GitHub alerts into notes', async () => {
  const { html } = await render('> [!WARNING]\n> Careful.\n\n> [!note]\n>\n> Aside.\n\n> Quote.');
  assert.match(
    html,
    /<div class="note" role="note"><p class="note-title">Warning<\/p>\n<p>Careful\.<\/p>\n<\/div>/,
  );
  assert.match(html, /<p class="note-title">Note<\/p>\n<p>Aside\.<\/p>\n<\/div>/);
  assert.match(html, /<blockquote>\n<p>Quote\.<\/p>\n<\/blockquote>/);
  assert.doesNotMatch(html, /\[!/);
});

test('leaves a blockquote that only mentions an alert', async () => {
  const { html } = await render('> [!NOTE] on one line');
  assert.match(html, /<blockquote>\n<p>\[!NOTE\] on one line<\/p>/);
});

test('wraps tables in a box that scrolls and can be focused', async () => {
  const { html } = await render('| | `--a` | B "c" |\n| - | - | - |\n| 1 | 2 | 3 |');
  assert.match(
    html,
    /<div class="tbl" role="region" tabindex="0" aria-label="Table: --a, B &quot;c&quot;"><table>/,
  );
  assert.match(html, /<\/table><\/div>/);
});

test('keeps short inline code on one line', async () => {
  const short = 'a'.repeat(24);
  const long = 'a'.repeat(25);
  const { html } = await render(`\`${short}\` \`${long}\` \`<x>\``);
  assert.match(html, new RegExp(`<code class="nb">${short}</code> <code>${long}</code>`));
  assert.match(html, /<code class="nb">&lt;x&gt;<\/code>/);
});

test('gives shell blocks a copy button, and no other block', async () => {
  const button =
    '<button type="button" class="copy ghost icononly" hidden>' +
    '<svg class="ic" aria-hidden="true"><use href="#i-copy"/></svg><span>Copy</span></button>';
  for (const language of ['sh', 'bash', 'powershell']) {
    const { html } = await render(`\`\`\`${language}\nserv <dir>\n\`\`\``);
    assert.ok(
      html.includes(
        `<div class="block"><pre tabindex="0"><code>serv &lt;dir&gt;</code></pre>${button}</div>`,
      ),
      html,
    );
    assert.doesNotMatch(html, /data-copy|language-/);
  }
  for (const block of ['```toml\na = 1\n```', '```\ntext\n```', '    indented']) {
    const { html } = await render(block);
    assert.match(html, /<div class="block"><pre tabindex="0"><code>[^<]*<\/code><\/pre><\/div>/);
  }
});

test('lets the allowed raw HTML through', async (t) => {
  const images = await imagesDir(t, { 'a.png': png(1200, 800) });
  const { html } = await render(
    'x <a id="download-form"></a> y\n\n<p align="center">\n  <img src="images/a.png" alt="A &amp; b">\n</p>',
    { imagesDir: images },
  );
  assert.match(html, /x <a id="download-form"><\/a> y/);
  assert.match(
    html,
    /<p align="center">\n {2}<img class="shot" src="\.\.\/\.\.\/media\/a\.png" alt="A &amp; b" width="1200" height="800" loading="lazy" decoding="async">\n<\/p>/,
  );
});

test('refuses other raw HTML, with the line', async () => {
  const cases = [
    'sharing only <name>',
    '<script>alert(1)</script>',
    '<br>',
    '<!-- a comment -->',
    '<a href="https://example.com">x</a>',
    '<p align="left">x</p>',
    '<picture class="x"></picture>',
    '<p align="center">\n<div></div>\n</p>',
  ];
  for (const markdown of cases) {
    const [problem] = await problems(`first\n\n${markdown}`);
    const line = markdown.includes('<div>') ? 6 : 5;
    assert.match(problem, new RegExp(`^docs/one\\.md:${line}: `), markdown);
  }
  assert.match((await problems('`a`\n<name>'))[0], /:4: raw HTML "<name>" is not allowed/);
});

test('reads the size of a PNG, a JPEG and every kind of WebP', () => {
  const size = { width: 1482, height: 958 };
  const buffers = [png(1482, 958), jpeg(1482, 958)];
  buffers.push(...['VP8 ', 'VP8L', 'VP8X'].map((kind) => webp(kind, 1482, 958)));
  for (const buffer of buffers) assert.deepEqual(imageSize(buffer), size);
  assert.throws(() => imageSize(Buffer.from('GIF89a')), /not a PNG, JPEG or WebP/);
});

test('sizes Markdown images, keeps a given width, and lists the media', async (t) => {
  const images = await imagesDir(t, { 'a.png': png(1500, 1000), 'b.jpg': jpeg(1000, 500) });
  const { html, media } = await render(
    '![The *a* `shot`](images/a.png)\n\n<img src="images/b.jpg" alt="b" width="600">',
    { imagesDir: images },
  );
  assert.match(
    html,
    /<img class="shot" src="\.\.\/\.\.\/media\/a\.png" alt="The a shot" width="1500" height="1000" loading="lazy" decoding="async">/,
  );
  assert.match(html, /src="\.\.\/\.\.\/media\/b\.jpg" alt="b" width="600" height="300"/);
  assert.doesNotMatch(html, /srcset/);
  assert.deepEqual(media, ['a.png', 'b.jpg']);
});

test('serves the 1280px copy when there is one', async (t) => {
  const images = await imagesDir(t, {
    'a.png': png(3000, 1500, 300_000),
    'a-1280.webp': webp('VP8 ', 1280, 640),
  });
  const { html, media } = await render(
    '![a](images/a.png)\n\n<img src="images/a.png" alt="a" width="600">',
    { imagesDir: images },
  );
  const srcset = 'srcset="../../media/a-1280.webp 1280w, ../../media/a.png 3000w"';
  assert.ok(html.includes(`${srcset} sizes="(min-width: 1081px) 760px, 100vw"`), html);
  assert.ok(html.includes(`${srcset} sizes="600px"`), html);
  assert.deepEqual(media, ['a-1280.webp', 'a.png']);
});

test('wants a 1280px copy of an image over 250 kB', async (t) => {
  const images = await imagesDir(t, {
    'big.png': png(3000, 1500, 250_001),
    'fits.png': png(3000, 1500, 250_000),
  });
  await render('![a](images/fits.png)', { imagesDir: images });
  assert.deepEqual(await problems('![a](images/big.png)', { imagesDir: images }), [
    'docs/one.md:3: image "images/big.png" is over 250 kB and has no lighter copy. Make one: ' +
      'ffmpeg -y -i docs/images/big.png -vf scale=1280:-2:flags=lanczos ' +
      '-c:v libwebp -quality 82 -compression_level 6 docs/images/big-1280.webp',
  ]);
});

test('offers an animated clip only when motion is allowed', async (t) => {
  const images = await imagesDir(t, {
    'clip.webp': webp('VP8X', 1280, 720, { animated: true, bytes: 300_000 }),
    'still.webp': webp('VP8X', 1280, 720),
    'clip.jpg': jpeg(1920, 1080),
  });
  const { html, media } = await render(
    [
      '<picture>',
      '  <source type="image/webp" srcset="images/clip.webp">',
      '  <source srcset="images/still.webp" media="(prefers-color-scheme: dark)">',
      '  <img src="images/clip.jpg" alt="Demo">',
      '</picture>',
    ].join('\n'),
    { imagesDir: images },
  );
  assert.ok(
    html.includes(
      '<source type="image/webp" srcset="../../media/clip.webp" media="(prefers-reduced-motion: no-preference)">',
    ),
    html,
  );
  assert.ok(
    html.includes('<source srcset="../../media/still.webp" media="(prefers-color-scheme: dark)">'),
    html,
  );
  assert.match(html, /<img class="shot" src="\.\.\/\.\.\/media\/clip\.jpg"[^>]* loading="lazy"/);
  assert.deepEqual(media, ['clip.jpg', 'clip.webp', 'still.webp']);
});

test("gives a clip no still's 1280px copy when the two share a stem", async (t) => {
  const images = await imagesDir(t, {
    'edit.webp': webp('VP8X', 1280, 720, { animated: true, bytes: 300_000 }),
    'edit.png': png(3000, 1500, 300_000),
    'edit-1280.webp': webp('VP8 ', 1280, 640),
  });
  const { html } = await render(
    '<picture>\n  <source srcset="images/edit.webp">\n' +
      '  <img src="images/edit.png" alt="Demo">\n</picture>',
    { imagesDir: images },
  );
  assert.ok(
    html.includes(
      '<source srcset="../../media/edit.webp" media="(prefers-reduced-motion: no-preference)">',
    ),
    html,
  );
  assert.match(html, /<img [^>]*srcset="\.\.\/\.\.\/media\/edit-1280\.webp 1280w, /);
});

test('refuses any image that is not a file in docs/images', async (t) => {
  const images = await imagesDir(t, { 'a.txt': 'text' });
  const cases = [
    ['![a](https://example.com/a.png)', /:3: .*leaves the repository|must be images/],
    ['![a](../site/a.png)', /must be images\/<file>/],
    ['![a](images/gone.png)', /image "images\/gone\.png" is missing from docs\/images/],
    ['![a](images/a.txt)', /is not a PNG, JPEG or WebP image/],
    ['<img src="images/a.txt">', /<img> needs src and alt/],
    ['<img src="images/a.txt" alt="a" width="50%">', /use a number of pixels/],
    ['<source srcset="images/a.webp 2x">', /<source> takes one image/],
  ];
  for (const [markdown, expected] of cases) {
    const [problem] = await problems(markdown, { imagesDir: images });
    assert.match(problem, expected, markdown);
  }
});

const fence = (body) => `\`\`\`mermaid\n${body}\n\`\`\``;
const CHART = [
  'flowchart TD',
  '  accTitle: A "request" & its answer',
  '  accDescr: What happens to a request.',
  '  a["Request"] --> b{"Allowed?"}',
  '  b -->|"yes"| c["Served"]',
].join('\n');

test('draws diagrams as accessible SVG that follows the theme', async () => {
  const source = `${fence(CHART)}\n\n${fence(CHART)}`;
  const { html } = await render(source);
  const boxes = [
    ...html.matchAll(
      /<div class="diagram" role="region" tabindex="0" aria-label="Diagram, scrollable: A &quot;request&quot; &amp; its answer" style="--natural:\d+px">(<svg[\s\S]*?<\/svg>)<\/div>/g,
    ),
  ];
  assert.equal(boxes.length, 2);
  for (const [n, [, svg]] of boxes.entries()) {
    const id = `diagram-one-${n + 1}`;
    assert.doesNotMatch(svg, /<style|<foreignObject|<script|url\(| href=/);
    const found = [...svg.matchAll(/ id="([^"]*)"/g)].map((match) => match[1]);
    assert.deepEqual(found, [id, `${id}-title`, `${id}-desc`]);
    assert.match(svg, /var\(--mermaid-mainBkg/);
    assert.match(svg, /role="img"/);
  }
  assert.equal((await render(source)).html, html);
});

test('fails on a diagram it cannot draw well, with the line', async () => {
  const cases = [
    // The fence opens on line 3, so the line added after CHART is line 9.
    [`${CHART}\n  c[x --> d`, /^docs\/one\.md:9: diagram 1: Unclosed node label/],
    ['nonsense', /^docs\/one\.md:4: diagram 1: No diagram type detected/],
    [
      `---\nconfig:\n  look: neo\n---\n${CHART}`,
      /^docs\/one\.md:3: diagram 1: Config key "look" is ignored/,
    ],
    ['flowchart TD\n  a --> b', /^docs\/one\.md:3: diagram 1: needs accTitle and accDescr/],
    ['flowchart TD\n  accTitle: t\n  a --> b', /needs accTitle and accDescr/],
    [`${CHART}\n  c["café"]`, /^docs\/one\.md:9: diagram 1: "é" \(U\+00E9\) is not ASCII/],
  ];
  for (const [body, expected] of cases) {
    const errors = await problems(fence(body));
    assert.equal(errors.length, 1);
    assert.match(errors[0], expected, body);
  }
});

test('has a font table made from the font the site ships', async (t) => {
  const site = path.resolve(import.meta.dirname, '..');
  const output = path.join(await temporary(t), 'table.json');
  const args = (to) => [
    'site/node_modules/mermaid/dist/cli.js',
    'font-table',
    'site/src/fonts/geist-latin-wght-normal.woff2',
    '--family',
    'Geist',
    '--weight',
    '400,500',
    '-o',
    to,
  ];
  execFileSync(process.execPath, args(output), { cwd: path.dirname(site), stdio: 'pipe' });
  assert.equal(
    await fs.readFile(path.join(site, 'scripts', 'geist-font-table.json'), 'utf8'),
    await fs.readFile(output, 'utf8'),
    `The font table is stale. From the repository root, run: node ${args(
      'site/scripts/geist-font-table.json',
    ).join(' ')}`,
  );
});

test('has a manifest with titles and descriptions of a searchable length', () => {
  const guides = manifest.groups.flatMap((group) => group.guides);
  const files = [...guides, ...manifest.excluded].map((entry) => entry.file);
  for (const file of files) assert.match(file, /^[a-z0-9-]+\.md$/);
  assert.equal(new Set(files).size, files.length, 'a file is listed twice');

  const pages = [manifest.home, ...guides];
  for (const { title, description } of pages) {
    assert.ok(title.length <= 60, `${title.length} characters: ${title}`);
    const text = description.replaceAll('`', '');
    assert.ok(text.length >= 110 && text.length <= 160, `${text.length} characters: ${text}`);
    assert.equal((description.length - text.length) % 2, 0, `unpaired backtick: ${description}`);
  }
  for (const key of ['title', 'description']) {
    assert.equal(new Set(pages.map((page) => page[key])).size, pages.length, `a repeated ${key}`);
  }
});
