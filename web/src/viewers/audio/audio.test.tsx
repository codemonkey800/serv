import { fireEvent, render } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { info, resetInfo } from '../../api/info';
import type { Entry, Info } from '../../api/types';
import { navigate } from '../../app/router';
import { markThumbFailed, resetThumbFailures, thumbFailed } from '../../browser/sizes';
import { INFO, stubServer } from '../../browser/testutil';
import { synthEntry } from '../../viewer/kind';
import { resetPlaylist } from '../playlist/player';
import type { ViewerProps } from '../types';
import AudioViewer from '.';
import { findCover, trackTitle } from './playlist';

const e = (name: string, over: Partial<Entry> = {}): Entry => ({ ...synthEntry('/m/' + name), ...over });

function props(current: Entry, siblings: Entry[], over: Partial<ViewerProps> = {}): ViewerProps {
  return { entry: current, src: '/m/' + encodeURIComponent(current.name), siblings, onEnded() {}, setActions() {}, ...over };
}

const here = () => location.pathname + location.search;

let play: ReturnType<typeof vi.fn>;
beforeEach(() => {
  localStorage.clear();
  resetPlaylist();
  resetInfo();
  resetThumbFailures();
  navigate('/m/a.mp3?view');
  play = vi.fn(() => Promise.resolve());
  vi.spyOn(HTMLMediaElement.prototype, 'play').mockImplementation(play as never);
  vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {});
  // jsdom lays nothing out; give the playlist's scroll element a size.
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(340);
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(600);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('audio helpers', () => {
  it('finds the first cover, folder or front image, in any case', () => {
    expect(findCover([e('a.mp3'), e('Folder.PNG'), e('cover.jpg')])?.name).toBe('Folder.PNG');
    expect(findCover([e('front.webp')])?.name).toBe('front.webp');
    expect(findCover([e('cover.txt'), e('covers.jpg'), e('back.jpg'), e('cover')])).toBeNull();
  });

  it('titles a track by its name without the extension', () => {
    expect(trackTitle(e('Fado Night.mp3'))).toBe('Fado Night');
  });
});

describe('audio viewer', () => {
  it('renders only the visible part of a long playlist', () => {
    const many = Array.from({ length: 10_000 }, (_, i) => e(`t${String(i).padStart(5, '0')}.mp3`));
    const { container } = render(() => <AudioViewer {...props(many[0], many)} />);
    flush();
    const n = container.querySelectorAll('.pi').length;
    expect(n).toBeGreaterThan(5);
    expect(n).toBeLessThan(60);
    expect(container.querySelector('.plist h3')).toHaveTextContent('10000 tracks');
  });

  it('shows the title and a playlist of only the audio siblings, current highlighted', () => {
    const a = e('a.mp3');
    const sibs = [e('z.mp3'), e('pic.png'), a, e('doc.pdf'), e('b.ogg')];
    const { container } = render(() => <AudioViewer {...props(a, sibs)} />);
    flush();
    expect(container.querySelector('[data-title]')).toHaveTextContent('a');
    const rows = [...container.querySelectorAll('.pi')];
    expect(rows.map((r) => r.getAttribute('data-track'))).toEqual(['/m/z.mp3', '/m/a.mp3', '/m/b.ogg']);
    expect(rows[1]).toHaveClass('on');
    expect(rows[1]).toHaveAttribute('aria-current', 'true');
    expect(container.querySelectorAll('.pi.on')).toHaveLength(1);
    expect(container.querySelector('.plist h3')).toHaveTextContent('3 tracks');
  });

  it('uses the cover image as art, else the audio icon', () => {
    const a = e('a.mp3');
    const { container, unmount } = render(() => <AudioViewer {...props(a, [a, e('x.jpg'), e('Cover.JPG')])} />);
    expect(container.querySelector('.art img')).toHaveAttribute('src', '/m/Cover.JPG');
    unmount();
    const r = render(() => <AudioViewer {...props(a, [a, e('x.jpg')])} />);
    expect(r.container.querySelector('.art img')).toBeNull();
    expect(r.container.querySelector('.art svg')).not.toBeNull();
  });

  it('navigates to a clicked track', () => {
    const a = e('a.mp3');
    const { container } = render(() => <AudioViewer {...props(a, [a, e('b.mp3')])} />);
    flush();
    fireEvent.click(container.querySelector('[data-track="/m/b.mp3"]') as Element);
    expect(here()).toBe('/m/b.mp3?view');
  });

  it('calls onEnded when a track ends and the next file is the next track', () => {
    const onEnded = vi.fn();
    const a = e('a.mp3');
    const { container } = render(() => <AudioViewer {...props(a, [a, e('b.mp3')], { onEnded })} />);
    (container.querySelector('audio') as HTMLAudioElement).dispatchEvent(new Event('ended'));
    expect(onEnded).toHaveBeenCalledOnce();
  });

  it('skips non-audio siblings on ended, whatever the same-type toggle says', () => {
    const onEnded = vi.fn();
    const a = e('a.mp3');
    const { container } = render(() => <AudioViewer {...props(a, [a, e('pic.png'), e('b.mp3')], { onEnded })} />);
    (container.querySelector('audio') as HTMLAudioElement).dispatchEvent(new Event('ended'));
    expect(onEnded).not.toHaveBeenCalled();
    expect(here()).toBe('/m/b.mp3?view');
  });

  it('keeps playing on the next track after auto-advance', () => {
    const a = e('a.mp3');
    const b = e('b.mp3');
    const [cur, setCur] = createSignal(a, { ownedWrite: true });
    const { container } = render(() => (
      <AudioViewer {...props(a, [a, b], { onEnded: () => setCur(() => b) })} entry={cur()} src={'/m/' + cur().name} />
    ));
    flush();
    play.mockClear();
    (container.querySelector('audio') as HTMLAudioElement).dispatchEvent(new Event('ended'));
    flush();
    expect(container.querySelector('audio')).toHaveAttribute('src', '/m/b.mp3');
    expect(play).toHaveBeenCalledOnce();
  });

  it('shows Play again when the browser refuses to start the next track', async () => {
    play.mockImplementation(() => Promise.reject(new DOMException('blocked', 'NotAllowedError')));
    const a = e('a.mp3');
    const b = e('b.mp3');
    const [cur, setCur] = createSignal(a, { ownedWrite: true });
    const { container } = render(() => (
      <AudioViewer {...props(a, [a, b], { onEnded: () => setCur(() => b) })} entry={cur()} src={'/m/' + cur().name} />
    ));
    flush();
    const el = container.querySelector('audio') as HTMLAudioElement;
    el.dispatchEvent(new Event('play'));
    flush();
    expect(container.querySelector('.ctrls .play')).toHaveAttribute('aria-label', 'Pause');
    el.dispatchEvent(new Event('ended'));
    flush();
    await vi.waitFor(() => expect(container.querySelector('.ctrls .play')).toHaveAttribute('aria-label', 'Play'));
  });

  it('stops at the last track with repeat off, and wraps with repeat all', () => {
    const onEnded = vi.fn();
    const a = e('a.mp3');
    const c = e('c.mp3');
    const { container } = render(() => <AudioViewer {...props(c, [a, e('b.mp3'), c], { onEnded })} />);
    flush();
    const el = container.querySelector('audio') as HTMLAudioElement;
    el.dispatchEvent(new Event('ended'));
    expect(onEnded).not.toHaveBeenCalled();
    expect(here()).toBe('/m/a.mp3?view');
    expect(play).not.toHaveBeenCalled();

    fireEvent.click(container.querySelector('[data-repeat]') as Element);
    flush();
    el.dispatchEvent(new Event('ended'));
    expect(onEnded).toHaveBeenCalledOnce();
  });

  it('puts shuffle and repeat around the transport buttons, with no repeat switch', () => {
    const a = e('a.mp3');
    const { container } = render(() => <AudioViewer {...props(a, [a, e('b.mp3')])} />);
    flush();
    const names = [...container.querySelectorAll('.ctrls button')].map((b) => b.getAttribute('aria-label'));
    expect(names).toEqual(['Shuffle', 'Previous track', 'Play', 'Next track', 'Repeat']);
    expect(container.querySelector('[role="switch"]')).toBeNull();
    expect(container.querySelector('.vacts')).toBeNull();
    expect(container).not.toHaveTextContent('Repeat all');
  });

  it('cycles the repeat button through all, one and off, and stores each', () => {
    const a = e('a.mp3');
    const { container } = render(() => <AudioViewer {...props(a, [a])} />);
    const button = container.querySelector('[data-repeat]') as Element;
    for (const [mode, name, pressed] of [
      ['all', 'Repeat all', 'true'],
      ['one', 'Repeat one', 'true'],
      ['off', 'Repeat', 'false'],
    ]) {
      fireEvent.click(button);
      flush();
      expect(localStorage.getItem('serv:repeat')).toBe(mode);
      expect(button).toHaveAttribute('aria-label', name);
      expect(button).toHaveAttribute('aria-pressed', pressed);
    }
  });

  it("reads the old repeat switch's stored '1' as repeat all", () => {
    localStorage.setItem('serv:repeat', '1');
    resetPlaylist();
    const onEnded = vi.fn();
    const a = e('a.mp3');
    const b = e('b.mp3');
    const { container } = render(() => <AudioViewer {...props(b, [a, b], { onEnded })} />);
    flush();
    const button = container.querySelector('[data-repeat]');
    expect(button).toHaveAttribute('aria-label', 'Repeat all');
    expect(button).toHaveAttribute('aria-pressed', 'true');
    (container.querySelector('audio') as HTMLAudioElement).dispatchEvent(new Event('ended'));
    expect(onEnded).toHaveBeenCalledOnce();
  });

  it('plays the same track again with repeat one, without navigating', () => {
    localStorage.setItem('serv:repeat', 'one');
    resetPlaylist();
    const onEnded = vi.fn();
    const a = e('a.mp3');
    const { container } = render(() => <AudioViewer {...props(a, [a, e('b.mp3')], { onEnded })} />);
    flush();
    const el = container.querySelector('audio') as HTMLAudioElement;
    el.currentTime = 5;
    el.dispatchEvent(new Event('ended'));
    expect(el.currentTime).toBe(0);
    expect(play).toHaveBeenCalledOnce();
    expect(onEnded).not.toHaveBeenCalled();
    expect(here()).toBe('/m/a.mp3?view');
  });

  /** A viewer whose current track can be moved to wherever the route went. */
  function follow(tracks: Entry[]) {
    const [cur, setCur] = createSignal(tracks[0], { ownedWrite: true });
    const r = render(() => <AudioViewer {...props(tracks[0], tracks)} entry={cur()} src={'/m/' + cur().name} />);
    flush();
    return {
      ...r,
      sync() {
        flush();
        setCur(() => tracks.find((t) => `/m/${t.name}?view` === here())!);
        flush();
      },
    };
  }

  it('follows a shuffled order, and previous goes back to the track that played', () => {
    // Always draws the last of the tracks that haven't played.
    vi.spyOn(Math, 'random').mockReturnValue(0.99);
    const { container, sync } = follow([e('a.mp3'), e('b.mp3'), e('c.mp3'), e('d.mp3')]);
    const button = container.querySelector('[data-shuffle]') as Element;
    fireEvent.click(button);
    flush();
    expect(button).toHaveAttribute('aria-pressed', 'true');
    expect(localStorage.getItem('serv:shuffle')).toBe('1');

    const el = container.querySelector('audio') as HTMLAudioElement;
    el.dispatchEvent(new Event('ended'));
    expect(here()).toBe('/m/d.mp3?view');
    sync();
    el.dispatchEvent(new Event('ended'));
    expect(here()).toBe('/m/c.mp3?view');
    sync();
    fireEvent.click(container.querySelector('[data-prev]') as Element);
    expect(here()).toBe('/m/d.mp3?view');

    fireEvent.click(button);
    flush();
    expect(button).toHaveAttribute('aria-pressed', 'false');
    expect(localStorage.getItem('serv:shuffle')).toBe('0');
  });

  it('moves with n and p, and changes repeat and shuffle with r and s', () => {
    const { container, sync } = follow([e('a.mp3'), e('b.mp3'), e('c.mp3')]);
    fireEvent.keyDown(window, { key: 'n' });
    expect(here()).toBe('/m/b.mp3?view');
    sync();
    fireEvent.keyDown(window, { key: 'p' });
    expect(here()).toBe('/m/a.mp3?view');
    sync();
    fireEvent.keyDown(window, { key: 'r' });
    fireEvent.keyDown(window, { key: 's' });
    flush();
    expect(container.querySelector('[data-repeat]')).toHaveAttribute('data-repeat', 'all');
    expect(container.querySelector('[data-shuffle]')).toHaveAttribute('aria-pressed', 'true');
  });

  it('plays and pauses with Space', () => {
    const a = e('a.mp3');
    const { container } = render(() => <AudioViewer {...props(a, [a])} />);
    const el = container.querySelector('audio') as HTMLAudioElement;
    fireEvent.keyDown(window, { key: ' ' });
    expect(play).toHaveBeenCalledOnce();
    Object.defineProperty(el, 'paused', { configurable: true, get: () => false });
    fireEvent.keyDown(window, { key: ' ' });
    expect(HTMLMediaElement.prototype.pause).toHaveBeenCalledOnce();
  });

  it('wires Media Session metadata and track handlers, and clears them on unmount', () => {
    const handlers = new Map<string, ((d?: unknown) => void) | null>();
    const session = {
      metadata: null as unknown,
      setActionHandler: vi.fn((a: string, h: ((d?: unknown) => void) | null) => handlers.set(a, h)),
    };
    vi.stubGlobal('navigator', Object.assign(Object.create(navigator), { mediaSession: session }));
    class FakeMetadata {
      constructor(public init: { title: string; album: string; artwork: { src: string }[] }) {}
    }
    vi.stubGlobal('MediaMetadata', FakeMetadata);

    const a = e('a.mp3');
    const { unmount } = render(() => <AudioViewer {...props(a, [e('z.mp3'), a, e('b.mp3'), e('folder.jpg')])} />);
    flush();
    const md = session.metadata as FakeMetadata;
    expect(md).toBeInstanceOf(FakeMetadata);
    expect(md.init.title).toBe('a');
    expect(md.init.album).toBe('m');
    expect(md.init.artwork).toEqual([{ src: '/m/folder.jpg' }]);

    handlers.get('nexttrack')?.();
    expect(here()).toBe('/m/b.mp3?view');
    handlers.get('previoustrack')?.();
    expect(here()).toBe('/m/z.mp3?view');
    handlers.get('play')?.();
    expect(play).toHaveBeenCalled();

    unmount();
    expect(handlers.get('nexttrack')).toBeNull();
    expect(handlers.get('previoustrack')).toBeNull();
    expect(session.metadata).toBeNull();
  });
});

describe('embedded cover art', () => {
  const PROBE = '/__serv/thumb?path=/m/a.mp3&size=512';
  let probes: FakeImage[];

  /** Stands in for the off-page image, so a test decides whether it loads. */
  class FakeImage {
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    src = '';
    constructor() {
      probes.push(this);
    }
  }

  async function loadInfo(over: Partial<Info> = {}) {
    stubServer({ info: { ...INFO, ...over } });
    await info();
    flush();
  }

  function show(current: Entry, siblings: Entry[] = [current]) {
    const r = render(() => <AudioViewer {...props(current, siblings)} />);
    flush();
    return r;
  }

  beforeEach(() => {
    probes = [];
    vi.stubGlobal('Image', FakeImage);
  });

  it('shows the track art once it has loaded, the icon until then', async () => {
    await loadInfo();
    const { container } = show(e('a.mp3'));
    expect(probes.map((p) => p.src)).toEqual([PROBE]);
    expect(container.querySelector('.art img')).toBeNull();
    expect(container.querySelector('.art svg')).not.toBeNull();
    probes[0].onload?.();
    flush();
    expect(container.querySelector('.art img')).toHaveAttribute('src', PROBE);
  });

  it('keeps the icon for a track without art, and does not ask again', async () => {
    await loadInfo();
    const first = show(e('a.mp3'));
    probes[0].onerror?.();
    flush();
    expect(first.container.querySelector('.art img')).toBeNull();
    expect(first.container.querySelector('.art svg')).not.toBeNull();
    first.unmount();
    show(e('a.mp3'));
    expect(probes).toHaveLength(1);
  });

  it('leaves the grid thumbnail alone when its own probe fails', async () => {
    await loadInfo();
    show(e('a.mp3'));
    probes[0].onerror?.();
    flush();
    expect(thumbFailed('/m/a.mp3')).toBe(false);
    expect(thumbFailed(PROBE)).toBe(true);
  });

  it('does not ask for a track whose grid thumbnail already failed', async () => {
    await loadInfo();
    markThumbFailed('/m/a.mp3');
    show(e('a.mp3'));
    expect(probes).toHaveLength(0);
  });

  it("keeps the shown art when another file's thumbnail fails", async () => {
    await loadInfo();
    const { container } = show(e('a.mp3'));
    probes[0].onload?.();
    flush();
    markThumbFailed('/m/other.mp3');
    flush();
    expect(probes).toHaveLength(1);
    expect(container.querySelector('.art img')).toHaveAttribute('src', PROBE);
  });

  it('does not ask while the folder listing is still pending', async () => {
    await loadInfo();
    const a = e('a.mp3');
    const [pending, setPending] = createSignal(true, { ownedWrite: true });
    render(() => <AudioViewer {...props(a, [a])} pending={pending()} />);
    flush();
    expect(probes).toHaveLength(0);
    setPending(false);
    flush();
    expect(probes.map((p) => p.src)).toEqual([PROBE]);
  });

  it('ignores a late answer for a previous track', async () => {
    await loadInfo();
    const a = e('a.mp3');
    const b = e('b.mp3');
    const [cur, setCur] = createSignal(a, { ownedWrite: true });
    const { container } = render(() => <AudioViewer {...props(a, [a, b])} entry={cur()} />);
    flush();
    const late = probes[0];
    setCur(() => b);
    flush();
    expect(probes).toHaveLength(2);
    expect(late.onload).toBeNull();
    expect(late.onerror).toBeNull();
    expect(container.querySelector('.art img')).toBeNull();
  });

  it('prefers the folder cover and does not ask for the track art', async () => {
    await loadInfo();
    const a = e('a.mp3');
    const { container } = show(a, [a, e('cover.jpg')]);
    expect(probes).toHaveLength(0);
    expect(container.querySelector('.art img')).toHaveAttribute('src', '/m/cover.jpg');
  });

  it.each([{ ffmpeg: false }, { thumbs: false }])('does not ask when the server has %o', async (over) => {
    await loadInfo(over);
    show(e('a.mp3'));
    expect(probes).toHaveLength(0);
  });
});
