// The rules that keep a diagram's HTML labels as they were measured: outside `.md`, under base.css
// only. jsdom does no layout, so this reads the rules.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

const read = (path: string) => readFileSync(join(import.meta.dirname, path), 'utf8');
const base = read('../../styles/base.css');
const css = read('markdown.css');

afterEach(() => {
  document.body.innerHTML = '';
});

/** The declarations of `property` in the rule for `selector`. */
const declared = (sheet: string, selector: string, property: string) => {
  const rule = sheet.split('\n').find((line) => line.startsWith(`${selector}{`))!;
  return rule.match(new RegExp(`[{;]${property}:([^;}]*)`))?.[1];
};

describe('a diagram label', () => {
  it('keeps the height set on an image, which a Markdown image does not', () => {
    // The rule that sets `height:auto` on an image in a document.
    const selector = css.split('\n').find((line) => /^\.md img\b.*[{;]height:auto/.test(line))!.split('{')[0];
    document.body.innerHTML = '<div class="md"><img id="prose"><svg><foreignObject><div><img id="label"></div></foreignObject></svg></div>';
    expect(document.getElementById('prose')!.matches(selector)).toBe(true);
    expect(document.getElementById('label')!.matches(selector)).toBe(false);
  });

  it.each(['font', 'padding', 'border'])("draws a <kbd> with base.css's %s", (property) => {
    const value = declared(base, 'kbd', property);
    expect(value).toBeDefined();
    expect(declared(css, '.md .mmd-out foreignObject kbd', property)).toBe(value);
  });
});
