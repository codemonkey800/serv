import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';

const require = createRequire(import.meta.url);
const { resolveTheme, nextTheme } = require('../src/main.js');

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
