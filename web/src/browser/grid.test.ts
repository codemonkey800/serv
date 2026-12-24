import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { CONTENT_MAX, gridMetrics } from './Grid';

describe('gridMetrics', () => {
  it('adds columns as the window grows, up to the content cap', () => {
    expect(gridMetrics(390).cols).toBe(2);
    expect(gridMetrics(1024).cols).toBe(5);
    expect(gridMetrics(CONTENT_MAX).cols).toBe(7);
  });

  it('keeps the same tiles past the content cap', () => {
    expect(gridMetrics(2560)).toEqual(gridMetrics(CONTENT_MAX));
  });

  it('uses the same cap as the stylesheet', () => {
    const css = readFileSync(join(import.meta.dirname, '../styles/tokens.css'), 'utf8');
    expect(css).toContain(`--content-max:${CONTENT_MAX}px;`);
  });
});
