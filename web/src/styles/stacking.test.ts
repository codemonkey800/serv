// Stacking order between the header, its popovers, the viewer frame and modal scrims.
// jsdom does no layout, so this checks the cascaded z-index values from base.css.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

const css = readFileSync(join(import.meta.dirname, 'base.css'), 'utf8');
let style: HTMLStyleElement;

function z(sel: string): number {
  const v = getComputedStyle(document.querySelector(sel)!).zIndex;
  return v === 'auto' || v === '' ? 0 : Number(v);
}

beforeEach(() => {
  style = document.createElement('style');
  style.textContent = css;
  document.head.append(style);
});
afterEach(() => {
  style.remove();
  document.body.innerHTML = '';
});

// Same shape as App.tsx: the header and <main> are siblings, and what covers a folder lives in <main>.
const shell = (menu: boolean) => `
  <div class="app">
    <header class="hdr"><div class="hdr-top"><div class="actions"><div class="pop">
      ${menu ? '<div class="menu share" role="dialog"></div>' : ''}
    </div></div></div></header>
    <main class="main"><div class="vframe"></div></main>
    <div class="scrim"></div>
  </div>`;

describe('header stacking', () => {
  it('puts an open header popover above everything in <main>', () => {
    document.body.innerHTML = shell(true);
    // .main has no z-index, so .vframe competes with .hdr in the same stacking context.
    expect(getComputedStyle(document.querySelector('.main')!).zIndex).toMatch(/^(auto|)$/);
    expect(z('.hdr')).toBeGreaterThan(z('.vframe'));
  });

  it('keeps the closed header under modal scrims', () => {
    document.body.innerHTML = shell(false);
    expect(z('.hdr')).toBeLessThan(z('.scrim'));
    expect(z('.hdr')).toBeLessThan(z('.vframe'));
  });
});
