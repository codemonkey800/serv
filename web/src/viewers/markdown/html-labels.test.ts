// The guard over the real HTML labels plugin object, so a changed plugin shape fails here.
import { htmlLabels } from '@mermaid-js/plugin-html-labels';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { setPrefixForTest } from '../../app/prefix';
import { guardServMedia, mayLoadServMedia } from './html-labels';

afterEach(() => {
  vi.restoreAllMocks();
  setPrefixForTest(null);
});

describe('mayLoadServMedia', () => {
  it.each([
    ['a path', '<img src="/__serv/download?path=/big">'],
    ['a relative path', "<img src='__serv/download'>"],
    ['an unquoted source', '<img src=/__serv/download>'],
    ['an absolute URL', `<img src="${location.origin}/__serv/thumb">`],
    ['a protocol-relative URL', `<img src="//${location.host}/__serv/thumb">`],
    ['an encoded path', '<img src="/%5f_serv/download">'],
    ['HTML entities', '<img src="/&#95;&#x5f;serv/download">'],
    ['dot segments', '<img src="/docs/../__serv/x">'],
    ['encoded dot segments', '<img src="/docs/%2e%2e/__serv/x">'],
    ['backslashes', '<img src="\\__serv\\download">'],
    ['a tab in the path', '<img src="/__se\trv/x">'],
    ['upper case', '<IMG SRC="/__serv/x">'],
    ['a second attribute list line', '<img alt="a"\n  src="/__serv/x">'],
    // The plugin escapes what surrounds each of these, and keeps the tag.
    ['a comment', '<!-- <img src="/__serv/x"> -->'],
    ['a textarea', '<textarea><img src="/__serv/x"></textarea>'],
    ['a title', '<title><img src="/__serv/x"></title>'],
    ['an iframe', '<iframe><img src="/__serv/x"></iframe>'],
    ['a Markdown code span', '`<img src="/__serv/x">`'],
    // The value would run on into the rest of the label.
    ['a quote left open', '<img src="/a>/../\\_\\_serv/download"'],
    ['a shorthand with var()', '<span style="background: url(/__serv/x) var(--none,)">x</span>'],
    ['an escaped url() in a custom property', '<span style="--a: u\\72l(/__serv/x); background: var(--a)">x</span>'],
    ['an escape written as an entity', '<span style="--a: u&#92;72l(/__serv/x); background: var(--a)">x</span>'],
    ['url() in upper case', '<b style="background: URL(/__serv/x)">x</b>'],
    ['image-set()', `<b style='background: image-set("/__serv/x" 1x)'>x</b>`],
  ])('holds for %s', (_, label) => {
    expect(mayLoadServMedia(label)).toBe(true);
  });

  it('holds under a path prefix', () => {
    setPrefixForTest('/files');
    expect(mayLoadServMedia('<img src="/files/__serv/thumb">')).toBe(true);
  });

  it.each([
    'plain text about url() and \\ and /__serv/',
    'List<T> and a<b',
    'two<br/>lines<br />and<br>more',
    '<img src="pic.png" width="20" alt="a \'b\' c" />',
    '<img src=https://example.com/__serv/a.png>',
    '<img src="data:image/png;base64,iVBORw0KGgo=">',
    '<span style="color: red; margin: calc(1px + 2px)">x</span>',
    '<a href="/docs/a.md" title=x>go</a>',
    '<table><tr><td align=center>x</td></tr></table>',
  ])('lets %s through', (label) => {
    expect(mayLoadServMedia(label)).toBe(false);
  });
});

describe('guardServMedia', () => {
  it('declines a label that might load a /__serv/ route, and passes the rest on', () => {
    const box = vi.spyOn(htmlLabels.label!, 'box').mockReturnValue(undefined);
    const guarded = guardServMedia(htmlLabels);
    const [request, ctx] = [{}, {}] as unknown as Parameters<NonNullable<typeof htmlLabels.label>['box']> extends [string, infer R, infer C]
      ? [R, C]
      : never;
    guarded.label!.box('<img src="/__serv/x">', request, ctx);
    expect(box).not.toHaveBeenCalled();
    guarded.label!.box('<b>x</b>', request, ctx);
    expect(box).toHaveBeenCalledExactlyOnceWith('<b>x</b>', request, ctx);
  });

  it('leaves /__serv/ images out of the preload list', () => {
    vi.spyOn(htmlLabels.resources!, 'missing').mockReturnValue(
      ['/__serv/download', 'pic.png', '/x/../__serv/thumb'].map((name) => ({ kind: 'image' as const, name })),
    );
    const missing = guardServMedia(htmlLabels).resources!.missing;
    expect(missing(...([{}, {}] as unknown as Parameters<typeof missing>)).map((r) => r.name)).toEqual(['pic.png']);
  });

  it('keeps the rest of the plugin', () => {
    const guarded = guardServMedia(htmlLabels);
    expect(guarded.id).toBe('html-labels');
    expect(guarded.afterMount).toBe(htmlLabels.afterMount);
    expect(guarded.resources!.load).toBe(htmlLabels.resources!.load);
  });
});
