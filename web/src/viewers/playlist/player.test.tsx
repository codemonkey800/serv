import { fireEvent, render } from '@solidjs/testing-library';
import { createMemo, createRoot, createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { entry as zipEntry, navigate, path, viewUrl } from '../../app/router';
import { useShortcut } from '../../lib/keys';
import { toastItems } from '../../lib/toast';
import { synthEntry } from '../../viewer/kind';
import type { ViewerProps } from '../types';
import { AutoplayButton, RepeatButton, ShuffleButton } from './controls';
import { IconNext, IconPrev, IconRepeat, IconRepeatOne } from './icons';
import { createPlaylist, resetPlaylist, useMediaSession, type Playlist, type PlaylistOptions } from './player';
import { repeat, setRepeat, setShuffle, shuffle, videoAutoplay } from './settings';

const e = (name: string, over: Partial<Entry> = {}): Entry => ({ ...synthEntry('/m/' + name), ...over });
const here = () => location.pathname + location.search;

let play: ReturnType<typeof vi.fn<() => Promise<void>>>;
beforeEach(() => {
  localStorage.clear();
  resetPlaylist();
  navigate('/?view');
  flush();
  play = vi.fn(() => Promise.resolve());
  vi.spyOn(HTMLMediaElement.prototype, 'play').mockImplementation(play);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

type Options = Partial<Pick<PlaylistOptions, 'kind' | 'advance' | 'onReplay' | 'onBlocked' | 'rng'>> & {
  /** The file shown first: the first sibling unless said otherwise. */
  at?: Entry;
  /** The archive the siblings are entries of. */
  archive?: string;
  /** Start as the frame does before its listing is in: `pending`, with only the current file. */
  pending?: boolean;
};

/**
 * A media viewer in a stand-in frame: the current file follows the route, and `onEnded` steps to
 * the next sibling, as the viewer frame does.
 */
function mount(siblings: Entry[], o: Options = {}) {
  const urlFor = (x: Entry) => (o.archive ? viewUrl(o.archive, x.path) : viewUrl(x.path));
  const currentPath = () => zipEntry() ?? path();
  navigate(urlFor(o.at ?? siblings[0]));
  flush();

  const [sibs, setSibs] = createSignal(siblings, { ownedWrite: true });
  const [pending, setPending] = createSignal(!!o.pending, { ownedWrite: true });
  const onEnded = vi.fn(() => {
    const i = sibs().findIndex((x) => x.path === currentPath());
    navigate(urlFor(sibs()[(i + 1) % sibs().length]));
  });

  let pl!: Playlist;
  let el!: HTMLAudioElement;
  function Viewer(props: ViewerProps) {
    let media: HTMLAudioElement | undefined;
    pl = createPlaylist({
      kind: o.kind ?? 'audio',
      props,
      media: () => media,
      advance: o.advance ?? (() => true),
      onReplay: o.onReplay,
      onBlocked: o.onBlocked,
      rng: o.rng,
    });
    return <audio ref={(x) => (media = el = x)} src={props.src} onEnded={pl.ended} onPlaying={pl.started} />;
  }
  function Frame() {
    const current = createMemo(() => sibs().find((x) => x.path === currentPath()) ?? synthEntry(currentPath()));
    return (
      <Viewer
        entry={current()}
        src={'/raw' + current().path}
        siblings={pending() ? [current()] : sibs()}
        pending={pending()}
        onEnded={onEnded}
        setActions={() => {}}
      />
    );
  }
  const r = render(() => <Frame />);
  flush();

  return {
    ...r,
    onEnded,
    listed() {
      setPending(false);
      flush();
    },
    setSiblings: (next: Entry[]) => {
      setSibs(next);
      flush();
    },
    get pl() {
      return pl;
    },
    get el() {
      return el;
    },
    /** Runs `f` and lets the route and the effects settle. */
    act(f: () => void) {
      f();
      flush();
    },
    end() {
      el.dispatchEvent(new Event('ended'));
      flush();
    },
    /** The element's `playing`. */
    started() {
      el.dispatchEvent(new Event('playing'));
      flush();
    },
    /** The user's own move: a frame arrow, a swipe, Back. */
    visit(x: Entry) {
      navigate(urlFor(x));
      flush();
    },
    playing(on = true) {
      Object.defineProperty(el, 'paused', { configurable: true, get: () => !on });
    },
  };
}

const [a, b, c, d] = ['a.mp3', 'b.mp3', 'c.mp3', 'd.mp3'].map((n) => e(n));
const url = (x: Entry) => `${x.path}?view`;

describe('the playlist', () => {
  it('lists the files of its kind and the place of the current one', () => {
    const t = mount([e('pic.png'), a, e('v.mp4'), b, e('sub', { isDir: true, kind: 'directory' })], { at: b });
    expect(t.pl.tracks().map((x) => x.name)).toEqual(['a.mp3', 'b.mp3']);
    expect(t.pl.index()).toBe(1);
  });

  it('reads and settles without Solid warnings', () => {
    const warn = vi.spyOn(console, 'warn');
    const error = vi.spyOn(console, 'error');
    const t = mount([a, b, c]);
    t.act(t.pl.next);
    t.end();
    t.act(t.pl.prev);
    t.act(() => setShuffle(true));
    t.end();
    expect(warn).not.toHaveBeenCalled();
    expect(error).not.toHaveBeenCalled();
  });
});

describe('the end of a file', () => {
  it('lets the frame step when its next sibling is the next track', () => {
    const t = mount([a, b]);
    t.end();
    expect(t.onEnded).toHaveBeenCalledOnce();
    expect(here()).toBe(url(b));
  });

  it('navigates past files of other kinds itself', () => {
    const t = mount([a, e('pic.png'), e('v.mp4'), b]);
    t.end();
    expect(t.onEnded).not.toHaveBeenCalled();
    expect(here()).toBe(url(b));
  });

  it('plays the next file once, on the same element', () => {
    const t = mount([a, b]);
    const el = t.el;
    t.end();
    expect(t.el).toBe(el);
    expect(el).toHaveAttribute('src', '/raw/m/b.mp3');
    expect(play).toHaveBeenCalledOnce();
    // Nothing is left pending: a later move while paused plays nothing.
    t.act(t.pl.prev);
    expect(play).toHaveBeenCalledOnce();
  });

  it.each([
    ['repeat one', 'one', [a, b]],
    ['repeat all with one track', 'all', [a, e('pic.png')]],
  ] as const)('plays the same file again with %s', (_, mode, siblings) => {
    setRepeat(mode);
    const onReplay = vi.fn();
    const t = mount([...siblings], { onReplay });
    t.el.currentTime = 5;
    t.end();
    expect(onReplay).toHaveBeenCalledOnce();
    expect(t.el.currentTime).toBe(0);
    expect(play).toHaveBeenCalledOnce();
    expect(here()).toBe(url(a));
    expect(t.onEnded).not.toHaveBeenCalled();
  });

  it('stays put when it may not advance, unless repeat one replays', () => {
    const t = mount([a, b], { kind: 'audio', advance: () => false });
    for (const mode of ['off', 'all'] as const) {
      t.act(() => setRepeat(mode));
      t.end();
      expect(here()).toBe(url(a));
    }
    expect(play).not.toHaveBeenCalled();
    t.act(() => setRepeat('one'));
    t.end();
    expect(play).toHaveBeenCalledOnce();
  });

  it('stops after the last file with repeat off, and wraps with repeat all', () => {
    const t = mount([a, b, c], { at: c });
    t.end();
    expect(here()).toBe(url(c));
    expect(play).not.toHaveBeenCalled();
    t.act(() => setRepeat('all'));
    t.end();
    expect(here()).toBe(url(a));
    expect(play).toHaveBeenCalledOnce();
  });

  it('stops quietly when play is refused', async () => {
    play.mockImplementation(() => Promise.reject(new DOMException('', 'NotAllowedError')));
    const onBlocked = vi.fn();
    const t = mount([a, b, c], { onBlocked });
    t.end();
    await Promise.resolve();
    expect(here()).toBe(url(b));
    expect(onBlocked).toHaveBeenCalledOnce();
    expect(play).toHaveBeenCalledOnce();
    expect(t.pl.canSkip()).toBe(false);
    // Nothing is left pending.
    t.act(t.pl.next);
    expect(play).toHaveBeenCalledOnce();
  });

  it.each(['NotSupportedError', 'AbortError'])('may still skip a file when play() rejects with %s', async (name) => {
    play.mockImplementation(() => Promise.reject(new DOMException('', name)));
    const t = mount([a, b, c]);
    t.end();
    await Promise.resolve();
    expect(t.pl.canSkip()).toBe(true);
  });

  it('ignores a refusal that arrives after the file was left', async () => {
    let refuse!: (e: Error) => void;
    play.mockImplementationOnce(() => new Promise((_, reject) => (refuse = reject)));
    const onBlocked = vi.fn();
    const t = mount([a, b, c], { onBlocked });
    t.end();
    t.end();
    refuse(new DOMException('', 'NotAllowedError'));
    await Promise.resolve();
    expect(onBlocked).not.toHaveBeenCalled();
    expect(t.pl.canSkip()).toBe(false); // `c` is last
  });
});

describe('next and previous', () => {
  it('wrap whatever repeat says', () => {
    const t = mount([a, b, c], { at: c });
    t.act(t.pl.next);
    expect(here()).toBe(url(a));
    t.act(t.pl.prev);
    expect(here()).toBe(url(c));
    expect(t.onEnded).not.toHaveBeenCalled();
  });

  it('keep playing only if the file was playing', () => {
    const t = mount([a, b, c]);
    t.act(t.pl.next);
    expect(play).not.toHaveBeenCalled();
    t.playing();
    t.act(t.pl.next);
    expect(play).toHaveBeenCalledOnce();
  });

  it('restart the only track', () => {
    const t = mount([a, e('pic.png')]);
    for (const f of [t.pl.next, t.pl.prev]) {
      t.el.currentTime = 5;
      t.act(f);
      expect(t.el.currentTime).toBe(0);
      expect(here()).toBe(url(a));
    }
  });

  it('go to a picked track, or restart it when it is the current one', () => {
    const t = mount([a, b, c]);
    t.act(() => t.pl.goTo(c));
    expect(here()).toBe(url(c));
    t.el.currentTime = 5;
    t.act(() => t.pl.goTo(c));
    expect(t.el.currentTime).toBe(0);
    t.act(() => t.pl.goTo(null));
    expect(here()).toBe(url(c));
  });
});

describe('shuffle', () => {
  /** Always draws the last candidate. */
  const rng = () => 0.999;

  it('follows the drawn order, walks back through it, and continues in folder order when off', () => {
    const t = mount([a, b, c, d], { rng });
    t.act(() => setShuffle(true));
    t.end();
    expect(here()).toBe(url(d));
    t.end();
    expect(here()).toBe(url(c));
    t.act(t.pl.prev);
    expect(here()).toBe(url(d));
    t.act(t.pl.prev);
    expect(here()).toBe(url(a));
    // At the start of the history the file restarts.
    t.el.currentTime = 5;
    t.act(t.pl.prev);
    expect(t.el.currentTime).toBe(0);
    expect(here()).toBe(url(a));
    // Forward again through what played, before drawing.
    t.act(t.pl.next);
    expect(here()).toBe(url(d));
    t.act(t.pl.next);
    expect(here()).toBe(url(c));
    t.act(() => setShuffle(false));
    t.end();
    expect(here()).toBe(url(d));
  });

  it('asks the frame to step only in folder order', () => {
    setShuffle(true);
    const t = mount([a, b], { rng });
    t.end();
    expect(here()).toBe(url(b));
    expect(t.onEnded).not.toHaveBeenCalled();
  });

  it('records a move it did not ask for', () => {
    setShuffle(true);
    const t = mount([a, b, c, d], { rng });
    t.visit(c);
    t.act(t.pl.prev);
    expect(here()).toBe(url(a));
    // Forward to the visited file, which counts as played: the pass draws the other two, then ends.
    for (const x of [c, d, b, b]) {
      t.end();
      expect(here()).toBe(url(x));
    }
  });

  it('counts a picked track as played', () => {
    setShuffle(true);
    const t = mount([a, b, c], { rng });
    t.act(() => t.pl.goTo(c));
    t.end();
    expect(here()).toBe(url(b));
    t.act(t.pl.prev);
    expect(here()).toBe(url(c));
  });

  /** Shuffles a-d until the playlist stops: a, d, c, b. */
  function finishPass() {
    setShuffle(true);
    const t = mount([a, b, c, d], { rng });
    for (const x of [d, c, b]) {
      t.started();
      t.end();
      expect(here()).toBe(url(x));
    }
    // The last file, which the playlist reached by itself, ends the pass when it ends.
    t.started();
    t.end();
    expect(here()).toBe(url(b));
    return t;
  }

  it.each([
    ['the frame', (t: ReturnType<typeof mount>) => t.visit(a)],
    ['the playlist', (t: ReturnType<typeof mount>) => t.act(() => t.pl.goTo(a))],
  ])('starts a new pass with a file picked from %s after a finished one', (_, pick) => {
    const t = finishPass();
    pick(t);
    for (const x of [d, c, b, b]) {
      t.started();
      t.end();
      expect(here()).toBe(url(x));
    }
  });

  it('keeps the history when a new pass starts', () => {
    const t = finishPass();
    t.visit(a);
    t.act(t.pl.prev);
    expect(here()).toBe(url(b));
    t.act(t.pl.prev);
    expect(here()).toBe(url(c));
  });

  it('starts a new pass when the folder is reopened, once its listing is in', () => {
    finishPass().unmount();
    const t = mount([a, b, c, d], { at: a, rng, pending: true });
    t.listed();
    t.started();
    t.end();
    expect(here()).toBe(url(d));
  });

  it('leaves an unfinished pass alone while the listing is on its way', () => {
    setShuffle(true);
    const first = mount([a, b, c, d], { rng });
    first.end();
    first.unmount();
    // Back on a, which has played: alone in a pending listing, it would look like the whole pass.
    const t = mount([a, b, c, d], { at: a, rng, pending: true });
    t.listed();
    t.end();
    expect(here()).toBe(url(c));
  });

  it('starts a new pass when the file the last one ended on is played again', () => {
    const t = finishPass();
    t.started();
    for (const x of [d, c, a, a]) {
      t.end();
      expect(here()).toBe(url(x));
      t.started();
    }
  });

  it('keeps a finished pass finished while repeat one replays its last file', () => {
    const t = finishPass();
    t.started();
    // That was the user playing it again; finish the new pass too.
    for (const x of [d, c, a]) {
      t.end();
      expect(here()).toBe(url(x));
      t.started();
    }
    t.act(() => setRepeat('one'));
    t.end();
    t.started();
    t.act(() => setRepeat('off'));
    t.end();
    expect(here()).toBe(url(a));
  });

  it('keeps the pass across a file of another kind', () => {
    setShuffle(true);
    const t = mount([a, b, c], { rng });
    t.end();
    expect(here()).toBe(url(c));
    t.unmount();
    const again = mount([a, b, c], { at: c, rng });
    again.act(again.pl.prev);
    expect(here()).toBe(url(a));
  });

  it.each([
    ['another folder', {}, [synthEntry('/n/x.mp3'), synthEntry('/n/y.mp3')]],
    ['another kind', { kind: 'video' as const }, [e('x.mp4'), e('y.mp4')]],
    ['an archive', { archive: '/m/t.zip' }, [synthEntry('x.mp3'), synthEntry('y.mp3')]],
  ])('starts a new session in %s', (_, options, siblings) => {
    setShuffle(true);
    const t = mount([a, b], { rng });
    t.end();
    t.unmount();
    const other = mount(siblings, { rng, ...options });
    const url0 = here();
    other.el.currentTime = 5;
    other.act(other.pl.prev);
    expect(other.el.currentTime).toBe(0);
    expect(here()).toBe(url0);
  });

  it('forgets the session on resetPlaylist', () => {
    setShuffle(true);
    const t = mount([a, b], { rng });
    t.end();
    t.unmount();
    resetPlaylist();
    setShuffle(true);
    const again = mount([a, b], { at: b, rng });
    again.act(again.pl.prev);
    expect(here()).toBe(url(b));
  });
});

describe('inside an archive', () => {
  it('moves between the entries', () => {
    const entries = [synthEntry('pfx/a.mp3'), synthEntry('pfx/b.mp3')];
    const t = mount(entries, { archive: '/m/t.zip' });
    t.act(t.pl.next);
    expect(here()).toBe('/m/t.zip?view&entry=pfx%2Fb.mp3');
    expect(t.pl.trackUrl(entries[0])).toBe('/m/t.zip?view&entry=pfx%2Fa.mp3');
    t.act(() => setRepeat('all'));
    t.end();
    expect(here()).toBe('/m/t.zip?view&entry=pfx%2Fa.mp3');
  });
});

describe('files that cannot play', () => {
  it('are not passed over when the user opened them', () => {
    const t = mount([a, b]);
    expect(t.pl.canSkip()).toBe(false);
    t.act(t.pl.next);
    expect(t.pl.canSkip()).toBe(false);
  });

  it('are passed over once the playlist reached them by itself', () => {
    const replace = vi.spyOn(history, 'replaceState');
    const t = mount([a, b, c]);
    t.end();
    expect(t.pl.canSkip()).toBe(true);
    play.mockClear();
    t.act(t.pl.skip);
    expect(here()).toBe(url(c));
    expect(replace).toHaveBeenCalledWith(null, '', url(c));
    expect(play).toHaveBeenCalledOnce();
    expect(t.onEnded).toHaveBeenCalledOnce();
  });

  it('are not passed over once the user has gone to another file', () => {
    const t = mount([a, b, c, d]);
    t.end();
    t.visit(c);
    expect(t.pl.canSkip()).toBe(false);
    t.visit(b);
    expect(t.pl.canSkip()).toBe(false);
  });

  it('are not passed over once they have played', () => {
    const t = mount([a, b, c]);
    t.end();
    t.act(() => t.el.dispatchEvent(new Event('playing')));
    expect(t.pl.canSkip()).toBe(false);
  });

  it('are shown when there is nowhere to go', () => {
    const t = mount([a, b]);
    t.end();
    expect(t.pl.canSkip()).toBe(false);
    t.act(t.pl.skip);
    expect(here()).toBe(url(b));
  });

  it('are shown when autoplay is off', () => {
    const [advance, setAdvance] = createSignal(true, { ownedWrite: true });
    const t = mount([a, b, c], { advance });
    t.end();
    t.act(() => setAdvance(false));
    expect(t.pl.canSkip()).toBe(false);
  });

  it('are passed over at most once per track, until something plays', () => {
    setRepeat('all');
    const t = mount([a, b, c]);
    t.end();
    for (let i = 0; i < 3; i++) {
      expect(t.pl.canSkip()).toBe(true);
      t.act(t.pl.skip);
    }
    expect(t.pl.canSkip()).toBe(false);
    t.act(() => t.el.dispatchEvent(new Event('playing')));
    t.end();
    expect(t.pl.canSkip()).toBe(true);
  });

  it('can be drawn again under shuffle once another file has played', () => {
    setShuffle(true);
    setRepeat('all');
    let draw = 0;
    const t = mount([a, b, c], { rng: () => draw });
    t.end();
    t.act(t.pl.skip);
    expect(here()).toBe(url(c));
    t.act(() => t.el.dispatchEvent(new Event('playing')));
    // The new pass draws from `a` and `b`, the one passed over included.
    draw = 0.999;
    t.end();
    expect(here()).toBe(url(b));
  });

  it('are kept out of the shuffle history', () => {
    setShuffle(true);
    const t = mount([a, b, c, d], { rng: () => 0.999 });
    t.end();
    expect(here()).toBe(url(d));
    t.act(t.pl.skip);
    expect(here()).toBe(url(c));
    t.act(t.pl.prev);
    expect(here()).toBe(url(a));
  });
});

describe('keys', () => {
  const press = (key: string) => {
    fireEvent.keyDown(window, { key });
    flush();
  };
  const lastToast = () => toastItems().at(-1)?.message;

  it('n and p move through the playlist', () => {
    const t = mount([a, e('pic.png'), b]);
    press('n');
    expect(here()).toBe(url(b));
    press('p');
    expect(here()).toBe(url(a));
    expect(t.onEnded).not.toHaveBeenCalled();
  });

  it('r cycles repeat and says so', () => {
    mount([a]);
    for (const [mode, message] of [
      ['all', 'Repeat all'],
      ['one', 'Repeat one'],
      ['off', 'Repeat off'],
    ]) {
      press('r');
      expect(repeat()).toBe(mode);
      expect(lastToast()).toBe(message);
    }
  });

  it('s toggles shuffle and says so', () => {
    mount([a]);
    press('s');
    expect(shuffle()).toBe(true);
    expect(lastToast()).toBe('Shuffle on');
    press('s');
    expect(shuffle()).toBe(false);
    expect(lastToast()).toBe('Shuffle off');
  });

  it('leave the plain arrows to the frame', () => {
    const left = vi.fn();
    const right = vi.fn();
    const off = createRoot((dispose) => {
      useShortcut('ArrowLeft', left, { scope: 'viewer' });
      useShortcut('ArrowRight', right, { scope: 'viewer' });
      return dispose;
    });
    mount([a, b]);
    press('ArrowLeft');
    press('ArrowRight');
    expect(left).toHaveBeenCalledOnce();
    expect(right).toHaveBeenCalledOnce();
    expect(here()).toBe(url(a));
    off();
  });

  it('stop working once the viewer is gone', () => {
    const t = mount([a, b]);
    t.unmount();
    press('n');
    expect(here()).toBe(url(a));
  });
});

describe('the buttons', () => {
  const svg = (icon: () => unknown) => {
    const r = render(icon as () => Element);
    const html = r.container.innerHTML;
    r.unmount();
    return html;
  };

  it('repeat goes through its three states', () => {
    const { getByRole } = render(() => <RepeatButton />);
    const button = getByRole('button');
    const plain = svg(() => <IconRepeat />);
    const one = svg(() => <IconRepeatOne />);
    const states = [
      { name: 'Repeat', pressed: 'false', mode: 'off', icon: plain },
      { name: 'Repeat all', pressed: 'true', mode: 'all', icon: plain },
      { name: 'Repeat one', pressed: 'true', mode: 'one', icon: one },
      { name: 'Repeat', pressed: 'false', mode: 'off', icon: plain },
    ];
    states.forEach((s, i) => {
      if (i) {
        fireEvent.click(button);
        flush();
        expect(localStorage.getItem('serv:repeat')).toBe(s.mode);
      }
      expect(button).toHaveAccessibleName(s.name);
      expect(button).toHaveAttribute('aria-pressed', s.pressed);
      expect(button).toHaveAttribute('data-repeat', s.mode);
      expect(button).toHaveAttribute('title', `Repeat: ${s.mode} (r)`);
      expect(button.innerHTML).toBe(s.icon);
    });
  });

  it('shuffle and autoplay toggle and are remembered', () => {
    const { getByRole } = render(() => (
      <>
        <ShuffleButton />
        <AutoplayButton />
      </>
    ));
    const s = getByRole('button', { name: 'Shuffle' });
    const auto = getByRole('button', { name: 'Autoplay next video' });
    expect(s).toHaveAttribute('data-shuffle');
    expect(s).toHaveAttribute('aria-pressed', 'false');
    expect(auto).toHaveAttribute('data-autoplay');
    expect(auto).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(s);
    fireEvent.click(auto);
    flush();
    expect(s).toHaveAttribute('aria-pressed', 'true');
    expect(auto).toHaveAttribute('aria-pressed', 'false');
    expect(localStorage.getItem('serv:shuffle')).toBe('1');
    expect(localStorage.getItem('serv:autoplay')).toBe('0');
    expect(videoAutoplay()).toBe(false);
  });

  it('previous and next have their icons', () => {
    expect(svg(() => <IconPrev />)).toContain('<svg class="i"');
    expect(svg(() => <IconNext />)).not.toBe(svg(() => <IconPrev />));
  });
});

describe('useMediaSession', () => {
  it('sets the handlers and metadata, and clears both on unmount', () => {
    const handlers = new Map<string, ((d?: unknown) => void) | null>();
    const media = {
      metadata: null as unknown,
      setActionHandler: vi.fn((action: string, h: ((d?: unknown) => void) | null) => handlers.set(action, h)),
    };
    vi.stubGlobal('navigator', Object.assign(Object.create(navigator), { mediaSession: media }));
    class FakeMetadata {
      constructor(public init: { title: string }) {}
    }
    vi.stubGlobal('MediaMetadata', FakeMetadata);

    const calls = { prev: vi.fn(), next: vi.fn(), play: vi.fn(), pause: vi.fn() };
    const [title, setTitle] = createSignal('a', { ownedWrite: true });
    function Player() {
      useMediaSession({ ...calls, metadata: () => ({ title: title(), album: 'm', artwork: [{ src: '/c.jpg' }] }) });
      return null;
    }
    const { unmount } = render(() => <Player />);
    flush();
    expect((media.metadata as FakeMetadata).init).toEqual({ title: 'a', album: 'm', artwork: [{ src: '/c.jpg' }] });
    setTitle('b');
    flush();
    expect((media.metadata as FakeMetadata).init.title).toBe('b');

    handlers.get('previoustrack')?.();
    handlers.get('nexttrack')?.();
    handlers.get('play')?.();
    handlers.get('pause')?.();
    for (const f of Object.values(calls)) expect(f).toHaveBeenCalledOnce();

    unmount();
    for (const action of ['previoustrack', 'nexttrack', 'play', 'pause']) expect(handlers.get(action)).toBeNull();
    expect(media.metadata).toBeNull();
  });
});
