import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { build } from './build.mjs';

async function write(root, files) {
  for (const [name, content] of Object.entries(files)) {
    const target = path.join(root, name);
    await fs.mkdir(path.dirname(target), { recursive: true });
    await fs.writeFile(target, content);
  }
}

async function fixture(t, { src = {}, images = {}, out } = {}) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'serv-build-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const dirs = {
    srcDir: path.join(root, 'src'),
    imagesDir: path.join(root, 'images'),
    outDir: path.join(root, 'dist'),
  };
  await fs.mkdir(dirs.srcDir);
  await fs.mkdir(dirs.imagesDir);
  await write(dirs.srcDir, src);
  await write(dirs.imagesDir, images);
  if (out) {
    await fs.mkdir(dirs.outDir);
    await write(dirs.outDir, out);
  }
  return { root, ...dirs };
}

const read = (dir, name) => fs.readFile(path.join(dir, name), 'utf8');
const exists = (file) =>
  fs.stat(file).then(
    () => true,
    () => false,
  );

test('copies the source unchanged and reports each output file', async (t) => {
  const src = { 'index.html': '<p>hi</p>', 'fonts/a.woff2': 'font' };
  const dirs = await fixture(t, { src });
  const { files } = await build(dirs);
  assert.equal(await read(dirs.outDir, 'index.html'), '<p>hi</p>');
  assert.equal(await read(dirs.outDir, 'fonts/a.woff2'), 'font');
  assert.deepEqual(files, [
    { path: '.nojekyll', bytes: 0 },
    { path: 'fonts/a.woff2', bytes: 4 },
    { path: 'index.html', bytes: 9 },
  ]);
});

test('copies only the referenced images into media/', async (t) => {
  const dirs = await fixture(t, {
    src: { 'index.html': '<img src="media/terminal.png?v=1#top">' },
    images: { 'terminal.png': 'png', 'unused.png': 'no' },
  });
  await build(dirs);
  assert.equal(await read(dirs.outDir, 'media/terminal.png'), 'png');
  assert.equal(await exists(path.join(dirs.outDir, 'media/unused.png')), false);
});

test('reads every candidate of a srcset', async (t) => {
  const dirs = await fixture(t, {
    src: {
      'index.html': `<picture>
        <source srcset="media/a.webp 1x, media/b.webp 2x,media/c.webp 3x">
        <img srcset="media/d.png, media/e.png 640w" src="media/f.png">
      </picture>`,
    },
    images: Object.fromEntries(
      ['a.webp', 'b.webp', 'c.webp', 'd.png', 'e.png', 'f.png'].map((name) => [name, name]),
    ),
  });
  await build(dirs);
  assert.equal((await fs.readdir(path.join(dirs.outDir, 'media'))).length, 6);
});

test('finds media in poster, href, content, CSS url() and scripts', async (t) => {
  const names = ['poster.jpg', 'link.png', 'share.png', 'block.png', 'inline.png'];
  names.push('sheet.png', 'nested.png', 'script.webp', 'error.png');
  const dirs = await fixture(t, {
    src: {
      'index.html': `<video poster="media/poster.jpg"></video>
        <a href="./media/link.png">x</a>
        <meta property="og:image" content="https://codemonkey800.github.io/serv/media/share.png">
        <style>p { background: url(media/block.png) }</style>
        <p style="background: url('media/inline.png')"></p>
        <!-- <img src="media/commented.png"> -->
        <a href="https://github.com/codemonkey800/serv/blob/main/docs/media/no.png">x</a>`,
      '404.html': '<img src="/serv/media/error.png">',
      'styles.css': '/* url(media/old.png) */ a { background: url("media/sheet.png") }',
      'css/more.css': 'a { background: url(../media/nested.png) }',
      'main.js': "// 'media/gone.png'\nconst clip = 'media/script.webp'; fetch;",
    },
    images: Object.fromEntries(names.map((name) => [name, name])),
  });
  await build(dirs);
  const copied = await fs.readdir(path.join(dirs.outDir, 'media'));
  assert.deepEqual(copied.sort(), names.sort());
});

const scriptMedia = [
  `a.innerHTML = '<img src="media/markup.png?v=1#top">';`,
  `b.style.backgroundImage = 'url(media/background.png)';`,
  'a.innerHTML = `<div>${visible ? `<img src="media/nested.png">` : ""}<img src=media/outer.png></div>`;',
  String.raw`const pattern = /\/*$/;`,
  String.raw`if (visible) /[/*'\"]/.test(value);`,
  `a.src = 'media/after-regex.png';`,
  `const ratio = total / sizes['media/division.png'] / count;`,
  `// a.src = 'media/line-comment.png';`,
  `/* a.src = 'media/block-comment.png'; */`,
  'a.innerHTML = `<img src="media/prefix-${sizes[0] ?? "small"}.png">`;',
  `a.src = 'https://example.com/media/external.png';`,
].join('\n');
const scriptMediaNames = [
  'after-regex.png',
  'background.png',
  'division.png',
  'markup.png',
  'nested.png',
  'outer.png',
];

test('copies literal media from script markup, CSS and nested templates', async (t) => {
  const dirs = await fixture(t, {
    src: { 'main.js': scriptMedia },
    images: Object.fromEntries(scriptMediaNames.map((name) => [name, name])),
  });
  await build(dirs);
  assert.deepEqual((await fs.readdir(path.join(dirs.outDir, 'media'))).sort(), scriptMediaNames);
});

test('lists missing literal media in scripts without writing output', async (t) => {
  const dirs = await fixture(t, { src: { 'main.js': scriptMedia } });
  await assert.rejects(build(dirs), (error) => {
    assert.equal(
      error.message,
      `referenced media missing from ${dirs.imagesDir}:\n${scriptMediaNames.map((name) => `  media/${name}`).join('\n')}`,
    );
    return true;
  });
  assert.equal(await exists(dirs.outDir), false);
});

test('lists every missing media file in one error and writes nothing', async (t) => {
  const dirs = await fixture(t, {
    src: { 'index.html': '<img src="media/one.png"><img src="media/two.png">' },
    out: { '.nojekyll': '', 'old.html': 'old' },
  });
  await assert.rejects(build(dirs), (error) => {
    assert.match(error.message, /media\/one\.png/);
    assert.match(error.message, /media\/two\.png/);
    return true;
  });
  assert.equal(await read(dirs.outDir, 'old.html'), 'old');
});

test('writes an empty .nojekyll', async (t) => {
  const dirs = await fixture(t, { src: { '.nojekyll': 'not empty' } });
  await build(dirs);
  assert.equal(await read(dirs.outDir, '.nojekyll'), '');
});

test('empties an earlier build and accepts an empty directory', async (t) => {
  const earlier = await fixture(t, { out: { '.nojekyll': '', 'old/page.html': 'old' } });
  await build(earlier);
  assert.equal(await exists(path.join(earlier.outDir, 'old')), false);

  const empty = await fixture(t, { src: { 'a.txt': 'a' }, out: {} });
  await build(empty);
  assert.equal(await read(empty.outDir, 'a.txt'), 'a');
});

test('refuses to empty a directory that is not a previous build', async (t) => {
  const dirs = await fixture(t, { src: { 'a.txt': 'a' }, out: { 'precious.txt': 'keep' } });
  await assert.rejects(build(dirs), /no \.nojekyll/);
  assert.deepEqual(await fs.readdir(dirs.outDir), ['precious.txt']);
});

test('refuses an output directory that overlaps the source', async (t) => {
  const dirs = await fixture(t, { src: { '.nojekyll': '', 'index.html': 'x' } });
  await assert.rejects(build({ ...dirs, outDir: dirs.srcDir }), /overlaps/);
  await assert.rejects(build({ ...dirs, outDir: dirs.root }), /overlaps/);
  assert.equal(await read(dirs.srcDir, 'index.html'), 'x');
});

test('the CLI builds from any directory', async (t) => {
  const { root } = await fixture(t);
  const symbols = ['i-copy', 'i-check', 'i-chd', 'i-monitor', 'i-sun', 'i-moon']
    .map((id) => `<symbol id="${id}"></symbol>`)
    .join('');
  await write(root, {
    'site/src/index.html': `<script>try {} catch {}</script>${symbols}
      <svg class="logo"></svg><img src="media/a.png"><footer></footer>`,
    'site/docs-manifest.mjs': `export default {
      summary: 'A file server.',
      home: { title: 'Docs', description: 'Guides.' },
      groups: [{ title: 'Use', guides: [{ file: 'a.md', title: 'A', description: 'A.' }] }],
      excluded: [],
    };`,
    'docs/a.md': '# A\n',
    'docs/images/a.png': 'png',
    'docs/images/social-preview.png': 'png',
  });
  const scripts = path.join(root, 'site/scripts');
  await fs.mkdir(scripts, { recursive: true });
  for (const name of [
    'build.mjs',
    'docs-pages.mjs',
    'docs-markdown.mjs',
    'geist-font-table.json',
    'git-dates.mjs',
  ]) {
    await fs.copyFile(path.join(import.meta.dirname, name), path.join(scripts, name));
  }
  const modules = path.join(import.meta.dirname, '../node_modules');
  await fs.symlink(modules, path.join(root, 'site/node_modules'), 'junction');
  const script = path.join(scripts, 'build.mjs');

  const output = execFileSync(process.execPath, [script], { cwd: os.tmpdir(), encoding: 'utf8' });
  assert.match(output, /kB {2}media\/a\.png/);
  assert.match(output, /kB {2}docs\/a\/index\.html/);
  assert.match(output, /total \(8 files\)/);
  assert.equal(await read(root, 'site/dist/media/a.png'), 'png');

  await fs.rm(path.join(root, 'docs/images/a.png'));
  const failed = spawnSync(process.execPath, [script], { encoding: 'utf8' });
  assert.equal(failed.status, 1);
  assert.match(failed.stderr, /media\/a\.png/);

  // Every problem is printed, one to a line.
  await write(root, { 'docs/b.md': '# B\n', 'docs/c.md': '# C\n' });
  const unlisted = spawnSync(process.execPath, [script], { encoding: 'utf8' });
  assert.equal(unlisted.status, 1);
  assert.match(unlisted.stderr, /^docs\/b\.md: not in .*\ndocs\/c\.md: not in .*\n$/);

  // A build that stalls on a promise nothing settles has failed too.
  await write(root, {
    'site/docs-manifest.mjs': 'await new Promise(() => {});\nexport default {};',
  });
  const stalled = spawnSync(process.execPath, [script], { encoding: 'utf8' });
  assert.equal(stalled.status, 1);
  assert.equal(stalled.stdout, '');
});
