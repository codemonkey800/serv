import { describe, expect, it } from 'vitest';
import { formatRelativeTime, formatRetention, formatSize, naturalCompare } from './format';

describe('formatSize', () => {
  it.each([
    [0, '0 B'],
    [999, '999 B'],
    [1024, '1.0 KB'],
    [1536, '1.5 KB'],
    [10 * 1024, '10 KB'],
    [5 * 1024 ** 2, '5.0 MB'],
    [3.2 * 1024 ** 3, '3.2 GB'],
  ])('%d -> %s', (n, s) => expect(formatSize(n)).toBe(s));
  it('is empty for junk', () => {
    expect(formatSize(-1)).toBe('');
    expect(formatSize(NaN)).toBe('');
  });
});

describe('formatRetention', () => {
  it.each([
    [30 * 86400, '30 days'],
    [86400, '1 day'],
    [12 * 3600, '12 hours'],
    [90 * 60, '90 minutes'],
    [45, '45 seconds'],
  ])('%d -> %s', (n, s) => expect(formatRetention(n)).toBe(s));
});

describe('formatRelativeTime', () => {
  const now = Date.UTC(2026, 5, 15, 12);
  it('buckets', () => {
    expect(formatRelativeTime(now - 5_000, now)).toBe('just now');
    expect(formatRelativeTime(now + 5_000, now)).toBe('just now');
    expect(formatRelativeTime(now - 5 * 60_000, now)).toBe('5 min ago');
    expect(formatRelativeTime(now - 3 * 3_600_000, now)).toBe('3 h ago');
    expect(formatRelativeTime(now - 2 * 86_400_000, now)).toBe('2 d ago');
  });
  it('falls back to a date after a month', () => {
    expect(formatRelativeTime(now - 90 * 86_400_000, now)).toMatch(/Mar/);
    expect(formatRelativeTime(now - 800 * 86_400_000, now)).toMatch(/202\d/);
  });
});

describe('naturalCompare', () => {
  it('orders numbers by value and ignores case', () => {
    const l = ['img10.png', 'IMG2.png', 'img1.png', 'a.txt'].sort(naturalCompare);
    expect(l).toEqual(['a.txt', 'img1.png', 'IMG2.png', 'img10.png']);
  });
});
