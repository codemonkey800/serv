import { render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { describe, expect, it } from 'vitest';
import { ENTRY_KINDS, type Entry } from '../api/types';
import { loaders, viewerFor } from './registry';
import type { ViewerProps } from './types';

const entry: Entry = {
  name: 'a.xyz',
  path: '/a.xyz',
  kind: 'image',
  mime: 'image/png',
  size: 2048,
  mtime: 0,
  isDir: false,
  isSymlink: false,
  hidden: false,
};
const props: ViewerProps = { entry, src: '/a.xyz', siblings: [], onEnded() {}, setActions() {} };

describe('viewer registry', () => {
  it.each(ENTRY_KINDS)('resolves %s to a viewer component', async (kind) => {
    expect(loaders[kind]).toBeTypeOf('function');
    const mod = await loaders[kind]();
    expect(mod.default).toBeTypeOf('function');
    expect(viewerFor(kind)).toBeTypeOf('function');
  });

  it('maps code and text together, and other and directory to the fallback', async () => {
    expect((await loaders.text()).default).toBe((await loaders.code()).default);
    const fb = (await import('./fallback')).default;
    expect((await loaders.other()).default).toBe(fb);
    expect((await loaders.directory()).default).toBe(fb);
  });

  it('every stub renders the fallback', async () => {
    // These kinds have real viewers; the rest are still stubs.
    const real = ['image', 'video', 'audio', 'pdf', 'html', 'csv', 'json', 'archive', 'code', 'text', 'markdown'];
    const stubs = ENTRY_KINDS.filter((k) => !real.includes(k));
    for (const kind of stubs) {
      const Viewer = (await loaders[kind]()).default;
      const { container, unmount } = render(() => <Viewer {...props} entry={{ ...entry, kind }} />);
      flush();
      expect(container.querySelector('[data-viewer=fallback]'), kind).not.toBeNull();
      unmount();
    }
  });

  it('viewerFor renders through lazy()', async () => {
    const V = viewerFor('other');
    render(() => <V {...props} />);
    expect(await screen.findByText('a.xyz')).toBeInTheDocument();
  });
});
