import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import test from 'node:test';
import vm from 'node:vm';

const require = createRequire(import.meta.url);
const landing = require('../src/main.js');
const { resolveTheme, nextTheme, setupPanels, setupCopy, sectionBeingRead } =
  require('../src/docs.js');

const source = (name) => readFileSync(path.join(import.meta.dirname, '../src', name), 'utf8');

/** An object that keeps its listeners, so that a test can call them with any event. */
function listening(properties = {}) {
  const listeners = {};
  return {
    addEventListener: (type, listener) => {
      listeners[type] = listener;
    },
    fire: (type, event) => listeners[type]?.(event),
    ...properties,
  };
}

test('docs.js and main.js resolve and cycle the theme alike', () => {
  for (const stored of [null, undefined, '', 'system', 'light', 'dark', 'junk']) {
    for (const systemPrefersDark of [false, true]) {
      assert.equal(
        resolveTheme(stored, systemPrefersDark),
        landing.resolveTheme(stored, systemPrefersDark),
      );
    }
  }
  for (const current of ['system', 'light', 'dark', 'junk']) {
    assert.equal(nextTheme(current), landing.nextTheme(current));
  }
});

test('docs.js and main.js keep the theme under one storage key', () => {
  for (const name of ['docs.js', 'main.js']) {
    assert.match(source(name), /const key = 'serv-site-theme';/);
  }
});

/** Runs docs.js the way a browser does, on a page holding only what the test gives it. */
function load({ toggles = [], headings = [], lists = [], stored = {} } = {}) {
  const found = {
    '[data-theme-toggle]': toggles,
    '.block .copy': [],
    '.hd > [id]': headings,
    '.toc': lists,
  };
  const bar = listening({ contains: () => false, querySelector: () => null });
  const document = listening({
    documentElement: { dataset: {}, scrollHeight: 4000 },
    querySelector: (selector) => ({ '.docbar': bar })[selector] ?? null,
    querySelectorAll: (selector) => {
      assert.ok(selector in found, `unexpected selector ${selector}`);
      return found[selector];
    },
  });
  bar.ownerDocument = document;
  const window = listening();
  const frames = [];
  window.scroll = () => {
    window.fire('scroll');
    for (const frame of frames.splice(0)) frame();
  };
  vm.runInNewContext(source('docs.js'), {
    document,
    matchMedia: () => listening({ matches: false }),
    localStorage: {
      getItem: (key) => stored[key] ?? null,
      setItem: (key, value) => {
        stored[key] = value;
      },
    },
    addEventListener: window.addEventListener,
    requestAnimationFrame: (callback) => frames.push(callback),
    getComputedStyle: () => ({ scrollMarginTop: '24px' }),
    CSS: { escape: (text) => text },
    scrollY: 0,
    innerHeight: 800,
  });
  return { document, window, stored };
}

function toggle(label) {
  const use = { setAttribute: (_name, value) => (use.href = value) };
  const attributes = {};
  return listening({
    hidden: true,
    use,
    attributes,
    querySelector: (tag) => ({ span: label ?? null, use })[tag],
    setAttribute: (name, value) => (attributes[name] = value),
  });
}

test('both theme buttons show one choice, and keep it', () => {
  const icon = toggle();
  const text = { textContent: 'Theme: System' };
  const row = toggle(text);
  const { document, stored } = load({ toggles: [icon, row] });
  assert.equal(icon.hidden, false);
  assert.equal(row.hidden, false);

  row.fire('click');
  assert.equal(stored['serv-site-theme'], 'light');
  assert.equal(document.documentElement.dataset.theme, 'light');
  assert.equal(text.textContent, 'Theme: Light');
  assert.equal(row.use.href, '#i-sun');
  assert.equal(icon.attributes['aria-label'], 'Theme: light');
  assert.equal(icon.title, 'Theme: light');
  assert.equal(icon.use.href, '#i-sun');

  icon.fire('click');
  assert.equal(text.textContent, 'Theme: Dark');
  assert.equal(document.documentElement.dataset.theme, 'dark');
});

test('a stored theme is applied on load', () => {
  const icon = toggle();
  const { document } = load({ toggles: [icon], stored: { 'serv-site-theme': 'dark' } });
  assert.equal(document.documentElement.dataset.theme, 'dark');
  assert.equal(icon.use.href, '#i-moon');
});

test('a page restored by Back takes the theme chosen since', () => {
  const icon = toggle();
  const { document, window, stored } = load({ toggles: [icon] });
  stored['serv-site-theme'] = 'dark';

  window.fire('pageshow', { persisted: false });
  assert.equal(document.documentElement.dataset.theme, 'light');

  window.fire('pageshow', { persisted: true });
  assert.equal(document.documentElement.dataset.theme, 'dark');
  assert.equal(icon.use.href, '#i-moon');

  delete stored['serv-site-theme'];
  window.fire('pageshow', { persisted: true });
  assert.equal(icon.attributes['aria-label'], 'Theme: system');
});

test('loading on a page with no contents list does not throw', () => {
  // The docs home has no headings to mark; a guide with one section has a heading and no list.
  assert.doesNotThrow(() => load());
  assert.doesNotThrow(() => load({ headings: [{ id: 'only' }] }));
});

test('the section being read is marked in both contents lists', () => {
  let first = 10;
  let top = 500;
  const headings = [
    { id: 'first', getBoundingClientRect: () => ({ top: first }) },
    { id: 'second', getBoundingClientRect: () => ({ top }) },
  ];
  const list = () => {
    const links = ['first', 'second'].map((id) => {
      const attributes = new Set();
      return {
        id,
        attributes,
        setAttribute: (name) => attributes.add(name),
        removeAttribute: (name) => attributes.delete(name),
        closest: () => ({ clientHeight: 0 }),
      };
    });
    const box = { scrollTop: 0 };
    return {
      box,
      closest: () => box,
      marked: () => links.filter(({ attributes }) => attributes.size).map(({ id }) => id),
      querySelector: (selector) =>
        selector === '[aria-current]'
          ? (links.find(({ attributes }) => attributes.size) ?? null)
          : links.find(({ id }) => selector === `a[href="#${id}"]`),
    };
  };
  const lists = [list(), list()];
  const { window } = load({ headings, lists });
  for (const each of lists) assert.deepEqual(each.marked(), ['first']);

  top = 30;
  window.scroll();
  for (const each of lists) assert.deepEqual(each.marked(), ['second']);

  // One step back to the top, past every heading: nothing is read, and each list starts over.
  for (const each of lists) each.box.scrollTop = 200;
  first = 100;
  top = 500;
  window.scroll();
  for (const each of lists) {
    assert.deepEqual(each.marked(), []);
    assert.equal(each.box.scrollTop, 0);
  }
});

test('the section being read is the last one to reach the line', () => {
  const headings = [-300, 20, 36, 400].map((top) => ({ getBoundingClientRect: () => ({ top }) }));
  assert.equal(sectionBeingRead(headings, 36, false), headings[2]);
  assert.equal(sectionBeingRead(headings, -400, false), undefined);
  assert.equal(sectionBeingRead(headings, 36, true), headings[3]);
});

function panelsFixture() {
  const summary = { focused: false, focus: () => (summary.focused = true) };
  const panel = { open: true, querySelector: () => summary };
  const document = listening();
  const bar = listening({
    ownerDocument: document,
    contains: (node) => node.inBar,
    querySelector: (selector) => (selector === 'details[open]' && panel.open ? panel : null),
  });
  setupPanels(bar);
  const target = (inBar, link = false) => ({ inBar, closest: () => (link ? {} : null) });
  return { document, bar, panel, summary, target };
}

test('Escape closes the open panel and returns focus to its button', () => {
  const { document, panel, summary } = panelsFixture();
  document.fire('keydown', { key: 'Enter' });
  assert.equal(panel.open, true);
  document.fire('keydown', { key: 'Escape' });
  assert.equal(panel.open, false);
  assert.equal(summary.focused, true);
});

test('Escape with no panel open leaves focus where it is', () => {
  const { document, panel, summary } = panelsFixture();
  panel.open = false;
  document.fire('keydown', { key: 'Escape' });
  assert.equal(summary.focused, false);
});

test('a press outside the row closes the open panel', () => {
  const { document, panel, target } = panelsFixture();
  document.fire('click', { target: target(true) });
  assert.equal(panel.open, true);
  document.fire('click', { target: target(false) });
  assert.equal(panel.open, false);
});

test('choosing a link in a panel closes it', () => {
  const { document, panel, target } = panelsFixture();
  document.fire('click', { target: target(true, true) });
  assert.equal(panel.open, false);
});

test('moving focus out of the row closes the open panel', () => {
  const { bar, panel, target } = panelsFixture();
  bar.fire('focusout', { relatedTarget: null });
  bar.fire('focusout', { relatedTarget: target(true) });
  assert.equal(panel.open, true);
  bar.fire('focusout', { relatedTarget: target(false) });
  assert.equal(panel.open, false);
});

function copyFixture({ clipboard = true } = {}) {
  const code = { textContent: 'serv ~/Pictures\n' };
  const label = { textContent: 'Copy' };
  const icon = { setAttribute: (_name, value) => (icon.href = value) };
  const status = { textContent: '' };
  const writes = [];
  let selected;
  const button = listening({
    hidden: true,
    parentElement: { querySelector: (tag) => (tag === 'code' ? code : null) },
    querySelector: (tag) => ({ span: label, use: icon })[tag],
    ownerDocument: {
      defaultView: {
        navigator: {
          clipboard: clipboard ? { writeText: async (text) => writes.push(text) } : undefined,
        },
      },
      querySelector: (selector) => (selector === '#copy-status' ? status : null),
      activeElement: { focus() {} },
      body: { append() {} },
      execCommand: () => false,
      createElement: () => ({ focus() {}, select() {}, remove() {} }),
      createRange: () => ({ selectNodeContents: (node) => (selected = node) }),
      getSelection: () => ({ removeAllRanges() {}, addRange() {} }),
    },
  });
  setupCopy(button);
  return { button, code, label, icon, status, writes, selection: () => selected };
}

test('a Copy button copies its block, says so and resets', async (context) => {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const fixture = copyFixture();
  assert.equal(fixture.button.hidden, false);

  await fixture.button.fire('click');

  assert.deepEqual(fixture.writes, ['serv ~/Pictures']);
  assert.equal(fixture.label.textContent, 'Copied');
  assert.equal(fixture.icon.href, '#i-check');
  assert.equal(fixture.status.textContent, 'Copied to the clipboard.');

  context.mock.timers.tick(2000);
  assert.equal(fixture.label.textContent, 'Copy');
  assert.equal(fixture.icon.href, '#i-copy');
});

test('a refused clipboard selects the code and says so', async (context) => {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const fixture = copyFixture({ clipboard: false });

  await fixture.button.fire('click');

  assert.equal(fixture.selection(), fixture.code);
  assert.equal(fixture.label.textContent, 'Copy failed');
  assert.equal(fixture.status.textContent, 'The code is selected. Copy it with your keyboard.');
});

test('docs.css has a rule for every width a guide gives an image', () => {
  const docs = path.join(import.meta.dirname, '../../docs');
  const widths = readdirSync(docs)
    .filter((file) => file.endsWith('.md'))
    .flatMap((file) => [
      ...readFileSync(path.join(docs, file), 'utf8').matchAll(/<img\s[^>]*width="(\d+)"/g),
    ])
    .map(([, width]) => width);
  assert.ok(widths.length > 0);
  for (const width of new Set(widths)) {
    assert.ok(source('docs.css').includes(`.shot[width='${width}']`), `no rule for width=${width}`);
  }
});

test('docs.css keeps the jump offset off the page itself', () => {
  // As scroll-padding it also applied to the sticky row and the side columns, and tabbing through
  // the contents scrolled the page to the top.
  const css = source('docs.css').replace(/\/\*[\s\S]*?\*\//g, '');
  assert.doesNotMatch(css, /scroll-padding/);
  assert.match(css, /scroll-margin-top: var\(--jump\);/);
});
