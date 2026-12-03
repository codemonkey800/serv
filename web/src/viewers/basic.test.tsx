import { render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Entry, EntryKind } from '../api/types';
import AudioViewer from './audio';
import HtmlViewer from './html';
import ImageViewer from './image';
import type { ViewerAction, ViewerProps } from './types';
import VideoViewer from './video';

afterEach(() => {
  vi.restoreAllMocks();
});

function props(name: string, kind: EntryKind, mime: string, over: Partial<ViewerProps> = {}): ViewerProps {
  const entry: Entry = {
    name,
    path: '/d/' + name,
    kind,
    mime,
    size: 3_400_000,
    mtime: 0,
    isDir: false,
    isSymlink: false,
    hidden: false,
  };
  return { entry, src: '/d/' + encodeURIComponent(name), siblings: [entry], onEnded() {}, setActions() {}, ...over };
}

describe('image viewer', () => {
  it('shows the image in an img fit to contain', () => {
    const { container } = render(() => <ImageViewer {...props('a.png', 'image', 'image/png')} />);
    const img = container.querySelector('img');
    expect(img).toHaveAttribute('src', '/d/a.png');
    expect(img).toHaveClass('vimg');
  });

  it('loads SVGs through img, never inline', () => {
    const { container } = render(() => <ImageViewer {...props('logo.svg', 'image', 'image/svg+xml')} />);
    expect(container.querySelector('img')).toHaveAttribute('src', '/d/logo.svg');
    expect(container.querySelector('svg:not(.glyph):not(.i)')).toBeNull();
  });

  it.each(['IMG_2041.HEIC', 'x.heif'])('sends %s to the fallback with Download', (name) => {
    const { container } = render(() => <ImageViewer {...props(name, 'image', 'image/heic')} />);
    expect(container.querySelector('img')).toBeNull();
    expect(screen.getByRole('heading')).toHaveTextContent(`${name} can't be shown in this browser`);
    expect(screen.getByText(/^Download/)).toHaveAttribute('download', name);
  });
});

describe('video viewer', () => {
  it('falls back when canPlayType is empty for the type', () => {
    vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('');
    const { container } = render(() => <VideoViewer {...props('clip.mov', 'video', 'video/quicktime')} />);
    expect(container.querySelector('video')).toBeNull();
    expect(screen.getByRole('heading')).toHaveTextContent("This browser can't play MOV (video/quicktime)");
    expect(screen.getByText(/^Download/)).toBeInTheDocument();
  });

  it('plays a supported type with controls, and falls back on error', () => {
    vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('maybe');
    const { container } = render(() => <VideoViewer {...props('clip.mp4', 'video', 'video/mp4')} />);
    const v = container.querySelector('video') as HTMLVideoElement;
    expect(v).toHaveAttribute('src', '/d/clip.mp4');
    expect(v.controls).toBe(true);
    v.dispatchEvent(new Event('error'));
    flush();
    expect(container.querySelector('video')).toBeNull();
    expect(screen.getByRole('heading')).toHaveTextContent("This browser can't play MP4 (video/mp4)");
  });
});

describe('audio viewer', () => {
  it('has controls and calls onEnded when playback ends', () => {
    const onEnded = vi.fn();
    const p = props('song.mp3', 'audio', 'audio/mpeg', { onEnded });
    const next = { ...p.entry, name: 'zz.mp3', path: '/d/zz.mp3' };
    const { container } = render(() => <AudioViewer {...p} siblings={[p.entry, next]} />);
    const a = container.querySelector('audio') as HTMLAudioElement;
    expect(a.controls).toBe(true);
    expect(a).toHaveAttribute('src', '/d/song.mp3');
    a.dispatchEvent(new Event('ended'));
    expect(onEnded).toHaveBeenCalledOnce();
  });
});

describe('html viewer', () => {
  it('frames the page with allow-scripts only, and adds an Open page action', () => {
    let actions: ViewerAction[] = [];
    const open = vi.spyOn(window, 'open').mockReturnValue(null);
    const { container } = render(() => (
      <HtmlViewer {...props('page.html', 'html', 'text/html', { setActions: (a) => (actions = a) })} />
    ));
    flush();
    const f = container.querySelector('iframe');
    expect(f).toHaveAttribute('src', '/d/page.html');
    expect(f).toHaveAttribute('sandbox', 'allow-scripts');
    expect(actions.map((a) => a.label)).toEqual(['Open page']);
    actions[0].run();
    expect(open).toHaveBeenCalledWith('/d/page.html', '_blank', 'noopener');
  });
});
