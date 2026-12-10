import { afterEach, describe, expect, it } from 'vitest';
import { setSingleForTest, single } from './single';

afterEach(() => setSingleForTest(false));

describe('single', () => {
  it('defaults to false without the tag', () => {
    setSingleForTest(false);
    expect(single()).toBe(false);
  });

  it('reads the tag', () => {
    setSingleForTest(true);
    expect(single()).toBe(true);
  });

  it('ignores any other content', () => {
    setSingleForTest(false);
    const m = document.createElement('meta');
    m.name = 'serv-single-file';
    m.content = '0';
    document.head.appendChild(m);
    expect(single()).toBe(false);
    m.remove();
  });

  it('reads the tag once', () => {
    setSingleForTest(true);
    expect(single()).toBe(true);
    document.querySelector('meta[name="serv-single-file"]')!.setAttribute('content', '0');
    expect(single()).toBe(true);
  });
});
