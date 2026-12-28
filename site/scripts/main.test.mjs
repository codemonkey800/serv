import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import test from 'node:test';
import vm from 'node:vm';
import { readSite } from './build.mjs';

const require = createRequire(import.meta.url);
const { resolveTheme, nextTheme, setupClip, setupCopy } = require('../src/main.js');

test('resolveTheme honors stored light over a dark system', () => {
  assert.equal(resolveTheme('light', true), 'light');
});

test('resolveTheme honors stored dark over a light system', () => {
  assert.equal(resolveTheme('dark', false), 'dark');
});

test('resolveTheme follows a light system with no stored choice', () => {
  assert.equal(resolveTheme(null, false), 'light');
});

test('resolveTheme follows a dark system with no stored choice', () => {
  assert.equal(resolveTheme(null, true), 'dark');
});

test('resolveTheme follows the system for an unknown stored choice', () => {
  assert.equal(resolveTheme('junk', true), 'dark');
});

test('resolveTheme follows changes to the system when System is stored', () => {
  assert.equal(resolveTheme('system', false), 'light');
  assert.equal(resolveTheme('system', true), 'dark');
});

test('nextTheme cycles from System to Light', () => {
  assert.equal(nextTheme('system'), 'light');
});

test('nextTheme cycles from Light to Dark', () => {
  assert.equal(nextTheme('light'), 'dark');
});

test('nextTheme cycles from Dark to System', () => {
  assert.equal(nextTheme('dark'), 'system');
});

/** Runs setupTheme on a page with one theme button, in a light system. */
function themeFixture(stored) {
  const listeners = {};
  const use = { setAttribute: (_name, value) => (use.href = value) };
  const button = {
    hidden: true,
    querySelector: () => use,
    setAttribute: () => {},
    addEventListener: () => {},
  };
  const document = { documentElement: { dataset: {} }, querySelector: () => button };
  const module = { exports: {} };
  vm.runInNewContext(readFileSync(path.join(import.meta.dirname, '../src/main.js'), 'utf8'), {
    module,
    document,
    matchMedia: () => ({ matches: false, addEventListener: () => {} }),
    localStorage: { getItem: (key) => stored[key] ?? null },
    addEventListener: (type, listener) => (listeners[type] = listener),
  });
  module.exports.setupTheme();
  return { document, button, use, listeners };
}

test('a landing page restored by Back takes the theme chosen since', () => {
  const stored = {};
  const { document, button, use, listeners } = themeFixture(stored);
  stored['serv-site-theme'] = 'dark';

  listeners.pageshow({ persisted: false });
  assert.equal(document.documentElement.dataset.theme, 'light');

  listeners.pageshow({ persisted: true });
  assert.equal(document.documentElement.dataset.theme, 'dark');
  assert.equal(button.title, 'Theme: dark');
  assert.equal(use.href, '#i-moon');

  delete stored['serv-site-theme'];
  listeners.pageshow({ persisted: true });
  assert.equal(button.title, 'Theme: system');
});

function clipFixture(reduce = false, visible = true) {
  const source = { media: 'not all' };
  const image = new EventTarget();
  const picture = { querySelector: (tag) => ({ source, img: image })[tag] };
  const attributes = new Map([['aria-controls', 'demo-clip']]);
  const button = Object.assign(new EventTarget(), {
    ownerDocument: {
      getElementById(id) {
        assert.equal(id, 'demo-clip');
        return picture;
      },
    },
    dataset: { clipName: 'file browsing' },
    hidden: true,
    getAttribute: (name) => attributes.get(name),
    setAttribute: (name, value) => attributes.set(name, value),
  });
  const motion = Object.assign(new EventTarget(), { matches: reduce });
  let show;
  setupClip(button, motion, (element, callback) => {
    assert.equal(element, picture);
    show = callback;
  });
  if (visible) show();
  return { source, image, button, motion, show };
}

test('proof clips autoplay with no control when motion is allowed', () => {
  const { source, button } = clipFixture();
  assert.equal(source.media, 'all');
  assert.equal(button.hidden, true);
});

test('a clip keeps its still until it is on screen', () => {
  const { source, button, motion, show } = clipFixture(false, false);
  assert.equal(source.media, 'not all');
  assert.equal(button.hidden, true);
  motion.dispatchEvent(new Event('change'));
  assert.equal(source.media, 'not all');
  show();
  assert.equal(source.media, 'all');
});

test('coming on screen does not stop a clip started by hand', () => {
  const { source, button, show } = clipFixture(true, false);
  button.dispatchEvent(new Event('click'));
  show();
  assert.equal(source.media, 'all');
  assert.equal(button.textContent, 'Show still');
});

test('reduced motion keeps the still and offers playback on activation', () => {
  const { source, button } = clipFixture(true);
  assert.equal(source.media, 'not all');
  assert.equal(button.hidden, false);
  assert.equal(button.getAttribute('aria-label'), 'Play clip: file browsing');
  button.dispatchEvent(new Event('click'));
  assert.equal(source.media, 'all');
  assert.equal(button.textContent, 'Show still');
  button.dispatchEvent(new Event('click'));
  assert.equal(source.media, 'not all');
  assert.equal(button.textContent, 'Play clip');
});

test('clips follow changes to the motion preference', () => {
  const { source, button, motion } = clipFixture();
  motion.matches = true;
  motion.dispatchEvent(new Event('change'));
  assert.equal(source.media, 'not all');
  assert.equal(button.hidden, false);
  assert.equal(button.textContent, 'Play clip');
  motion.matches = false;
  motion.dispatchEvent(new Event('change'));
  assert.equal(source.media, 'all');
  assert.equal(button.hidden, true);
});

test('a failed clip restores the still and offers a retry', () => {
  const { source, image, button } = clipFixture(true);
  button.dispatchEvent(new Event('click'));
  image.dispatchEvent(new Event('error'));
  assert.equal(source.media, 'not all');
  assert.equal(button.textContent, 'Retry clip');
  button.dispatchEvent(new Event('click'));
  assert.equal(source.media, 'all');
  assert.equal(button.textContent, 'Show still');
});

async function copyMarkup() {
  const { sources } = await readSite(path.join(import.meta.dirname, '../src'));
  const { tags } = sources.find(({ path }) => path === 'index.html');
  const voidTags = new Set('area base br col embed hr img input link meta param source track wbr'.split(' '));
  const open = [];
  const buttons = [];
  const commands = [];
  for (const tag of tags) {
    if (tag.closing) {
      const start = open.findLastIndex(({ name }) => name === tag.name);
      if (start !== -1) open.length = start;
      continue;
    }
    const node = { ...tag, ancestors: [...open] };
    if (tag.name === 'button' && tag.attrs.get('class')?.split(/\s+/).includes('copy')) {
      buttons.push(node);
    }
    if (tag.name === 'code' && tag.attrs.has('data-copy')) {
      commands.push({ ...node, dataset: { copy: tag.attrs.get('data-copy') } });
    }
    if (!voidTags.has(tag.name)) open.push(node);
  }
  return { buttons, commands };
}

function copyFixture(markup, commands, allowClipboard = true) {
  const parent = markup.ancestors.at(-1);
  const label = { textContent: 'Copy' };
  const icon = { setAttribute: (_name, value) => { icon.href = value; } };
  const status = { textContent: '' };
  const writes = [];
  let click;
  let selected;
  let message;
  const button = {
    hidden: markup.attrs.has('hidden'),
    parentElement: {
      tagName: parent.name.toUpperCase(),
      querySelector(selector) {
        if (selector === ':scope > code[data-copy]') {
          return commands.find(({ ancestors }) => ancestors.at(-1) === parent) ?? null;
        }
        assert.equal(selector, 'code[data-copy]');
        return commands.find(({ ancestors }) => ancestors.includes(parent)) ?? null;
      },
    },
    querySelector: (tag) => ({ span: label, svg: { querySelector: () => icon } })[tag],
    addEventListener: (event, callback) => {
      assert.equal(event, 'click');
      click = callback;
    },
    ownerDocument: {
      defaultView: {
        navigator: { clipboard: allowClipboard ? { writeText: async (text) => writes.push(text) } : undefined },
      },
      querySelector: (selector) => {
        assert.equal(selector, '#copy-status');
        return status;
      },
      activeElement: { focus() {} },
      body: { append() {} },
      execCommand: () => false,
      createElement: (tagName) => ({ tagName, focus() {}, select() {}, remove() {} }),
      createRange: () => ({ selectNodeContents: (node) => { selected = node; } }),
      getSelection: () => ({ removeAllRanges() {}, addRange() {} }),
    },
  };
  for (const command of commands) {
    command.parentElement = { append: (node) => { message = node; } };
  }
  const motion = Object.assign(new EventTarget(), { matches: true });
  const reset = setupCopy(button, motion);
  return { button, label, icon, status, writes, click, reset, selection: () => selected, feedback: () => message };
}

test('every landing page Copy button copies its own command and announces success', async () => {
  const { buttons, commands } = await copyMarkup();
  const quickStart = buttons.filter(({ ancestors }) => ancestors.at(-2).attrs.get('class') === 'qlist');
  assert.equal(quickStart.length, 5);
  assert.ok(buttons.length > quickStart.length);

  for (const markup of [...quickStart, ...buttons.filter((button) => !quickStart.includes(button))]) {
    const parent = markup.ancestors.at(-1);
    const ownCommands = commands.filter(({ ancestors }) => ancestors.includes(parent));
    assert.equal(ownCommands.length, 1);
    const [command] = ownCommands;
    if (quickStart.includes(markup)) {
      assert.equal(parent.name, 'li');
      assert.equal(command.ancestors.at(-2), parent);
      assert.equal(command.ancestors.at(-1).name, 'span');
    }
    const fixture = copyFixture(markup, commands);
    try {
      assert.equal(fixture.button.hidden, false);
      await fixture.click();
      assert.deepEqual(fixture.writes, [command.dataset.copy]);
      assert.equal(fixture.label.textContent, 'Copied');
      assert.equal(fixture.icon.href, '#i-check');
      assert.equal(fixture.status.textContent, 'Command copied to the clipboard.');
    } finally {
      fixture.reset();
    }
  }
});

test('a denied Quick start copy selects the command and places fallback text in the row', async () => {
  const { buttons, commands } = await copyMarkup();
  const command = commands.find(({ dataset }) => dataset.copy === 'serv ~/Pictures');
  const markup = buttons.find(({ ancestors }) => ancestors.at(-1) === command.ancestors.at(-2));
  const fixture = copyFixture(markup, commands, false);

  await fixture.click();

  assert.equal(fixture.selection(), command);
  assert.equal(fixture.label.textContent, 'Copy failed');
  assert.equal(fixture.feedback().tagName, 'span');
  assert.equal(fixture.feedback().className, 'copy-message');
  assert.equal(fixture.status.textContent, 'The command is selected. Copy it with your keyboard.');
  assert.equal(fixture.feedback().textContent, fixture.status.textContent);
});
