import { render, screen } from '@solidjs/testing-library';
import { describe, expect, it } from 'vitest';
import type { Entry } from '../../api/types';
import Fallback from './index';

const entry: Entry = {
  name: 'blob.bin',
  path: '/d/blob.bin',
  kind: 'other',
  mime: 'application/octet-stream',
  size: 1536,
  mtime: 0,
  isDir: false,
  isSymlink: false,
  hidden: false,
};
const props = { entry, src: '/d/blob.bin', siblings: [], onEnded() {}, setActions() {} };

describe('fallback viewer', () => {
  it('shows name, size, reason, Download and Open raw', () => {
    render(() => <Fallback {...props} />);
    expect(screen.getByText('blob.bin')).toBeInTheDocument();
    expect(screen.getByText(/no preview/i)).toBeInTheDocument();
    const dl = screen.getByText('Download · 1.5 KB');
    expect(dl).toHaveAttribute('href', '/d/blob.bin');
    expect(dl).toHaveAttribute('download', 'blob.bin');
    expect(screen.getByText('Open raw')).toHaveAttribute('target', '_blank');
  });

  it('uses a custom reason as the headline', () => {
    render(() => <Fallback {...props} reason="Too big to preview." />);
    expect(screen.getByRole('heading')).toHaveTextContent('Too big to preview.');
    expect(screen.queryByText(/no preview/i)).toBeNull();
  });
});
