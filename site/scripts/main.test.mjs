import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';

const require = createRequire(import.meta.url);
const { resolveTheme, nextTheme, setupClip } = require('../src/main.js');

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

function clipFixture(reduce = false) {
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
  setupClip(button, motion);
  return { source, image, button, motion };
}

test('proof clips start on stills and switch between playback and the still on activation', () => {
  const { source, button } = clipFixture();
  assert.equal(source.media, 'not all');
  assert.equal(button.hidden, false);
  assert.equal(button.getAttribute('aria-label'), 'Play clip: file browsing');
  button.dispatchEvent(new Event('click'));
  assert.equal(source.media, '(prefers-reduced-motion: no-preference)');
  assert.equal(button.textContent, 'Show still');
  button.dispatchEvent(new Event('click'));
  assert.equal(source.media, 'not all');
  assert.equal(button.textContent, 'Play clip');
});

test('reduced motion keeps the still until playback is permitted and activated', () => {
  const { source, button, motion } = clipFixture(true);
  button.dispatchEvent(new Event('click'));
  assert.equal(source.media, 'not all');
  assert.equal(button.getAttribute('aria-disabled'), 'true');
  motion.matches = false;
  motion.dispatchEvent(new Event('change'));
  assert.equal(source.media, 'not all');
  button.dispatchEvent(new Event('click'));
  assert.equal(button.textContent, 'Show still');
  motion.matches = true;
  motion.dispatchEvent(new Event('change'));
  assert.equal(source.media, 'not all');
  assert.equal(button.textContent, 'Motion off');
  assert.equal(button.getAttribute('aria-disabled'), 'true');
});

test('a failed clip restores the still and offers a retry', () => {
  const { source, image, button } = clipFixture();
  button.dispatchEvent(new Event('click'));
  image.dispatchEvent(new Event('error'));
  assert.equal(source.media, 'not all');
  assert.equal(button.textContent, 'Retry clip');
  button.dispatchEvent(new Event('click'));
  assert.equal(source.media, '(prefers-reduced-motion: no-preference)');
  assert.equal(button.textContent, 'Show still');
});
