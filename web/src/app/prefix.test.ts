import { afterEach, describe, expect, it } from 'vitest';
import { isServUrl, prefix, setPrefixForTest, stripPrefix, withPrefix } from './prefix';

afterEach(() => setPrefixForTest(null));

describe('no tag', () => {
  it('is the empty prefix and the helpers are identity', () => {
    setPrefixForTest(null);
    expect(prefix()).toBe('');
    expect(withPrefix('/a')).toBe('/a');
    expect(stripPrefix('/a')).toBe('/a');
    expect(isServUrl('/__serv/api/info')).toBe(true);
    expect(isServUrl('/a')).toBe(false);
  });

  it('treats an empty tag as no prefix', () => {
    setPrefixForTest('');
    expect(prefix()).toBe('');
  });
});

describe('a good tag', () => {
  it('reads one and several segments', () => {
    setPrefixForTest('/files');
    expect(prefix()).toBe('/files');
    setPrefixForTest('/a/b.c_d~e-1');
    expect(prefix()).toBe('/a/b.c_d~e-1');
  });

  it('reads the tag once', () => {
    setPrefixForTest('/files');
    expect(prefix()).toBe('/files');
    document.querySelector('meta[name="serv-path-prefix"]')!.setAttribute('content', '/other');
    expect(prefix()).toBe('/files');
  });

  it('withPrefix prepends', () => {
    setPrefixForTest('/files');
    expect(withPrefix('/a%20b/')).toBe('/files/a%20b/');
    expect(withPrefix('/')).toBe('/files/');
    expect(withPrefix('/__serv/api/info')).toBe('/files/__serv/api/info');
  });

  it('stripPrefix removes only a whole leading segment', () => {
    setPrefixForTest('/files');
    expect(stripPrefix('/files/a')).toBe('/a');
    expect(stripPrefix('/files/')).toBe('/');
    expect(stripPrefix('/files')).toBe('/');
    expect(stripPrefix('/files?view')).toBe('/?view');
    expect(stripPrefix('/files/a?x=1#h')).toBe('/a?x=1#h');
    expect(stripPrefix('/filesystem/a')).toBe('/filesystem/a');
    expect(stripPrefix('/other/a')).toBe('/other/a');
    expect(stripPrefix('/a')).toBe('/a');
  });

  it('isServUrl looks past the prefix', () => {
    setPrefixForTest('/files');
    expect(isServUrl('/files/__serv/download?path=/a')).toBe(true);
    expect(isServUrl('/__serv/download')).toBe(true); // outside the prefix: left unchanged, still a serv URL
    expect(isServUrl('/files/a/')).toBe(false);
    expect(isServUrl('/files/__serv')).toBe(false);
  });
});

describe('a bad tag', () => {
  it.each(['files', '/files/', '//files', '/a b', '/a?b', '/a//b', '/..%2f', '/"x', '/a/'])('ignores %j', (bad) => {
    setPrefixForTest(bad);
    expect(prefix()).toBe('');
    expect(withPrefix('/a')).toBe('/a');
    expect(stripPrefix('/a')).toBe('/a');
  });
});
