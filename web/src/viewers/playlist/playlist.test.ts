import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { synthEntry } from '../../viewer/kind';
import {
  afterEnd,
  heard,
  HISTORY_MAX,
  mediaTracks,
  nextTrack,
  passOver,
  prevTrack,
  shuffleNext,
  shufflePrev,
  startShuffle,
  visit,
  type Repeat,
  type Shuffle,
} from './order';
import {
  cycleRepeat,
  repeat,
  resetPlaylistSettings,
  setRepeat,
  setShuffle,
  setVideoAutoplay,
  shuffle,
  videoAutoplay,
} from './settings';

const e = (name: string, over: Partial<Entry> = {}): Entry => ({ ...synthEntry('/m/' + name), ...over });
const list = (n: number) => Array.from({ length: n }, (_, i) => e(`${i}.mp3`));
const p = (name: string) => '/m/' + name;

/** mulberry32: a small seeded generator, so a shuffle can be replayed. */
function seeded(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), a | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Draws until the pass is used up, returning what played after `current`. */
function drain(s: Shuffle, tracks: Entry[], current: string, rng: () => number) {
  const played: string[] = [];
  for (;;) {
    const r = shuffleNext(s, tracks, current, false, rng);
    if (!r.to) return { played, state: s, current };
    s = r.state;
    current = r.to.path;
    played.push(current);
    if (played.length > tracks.length) throw new Error('the pass never ends');
  }
}

describe('tracks', () => {
  it('keeps the files of one kind in the given order', () => {
    const sibs = [
      e('b.flac'),
      e('cover.jpg'),
      e('clip.mp4'),
      e('a.mp3'),
      e('sub.mp3', { isDir: true }),
      e('notes.txt'),
      e('c.m4a'),
      e('d.webm'),
    ];
    expect(mediaTracks(sibs, 'audio').map((t) => t.name)).toEqual(['b.flac', 'a.mp3', 'c.m4a']);
    expect(mediaTracks(sibs, 'video').map((t) => t.name)).toEqual(['clip.mp4', 'd.webm']);
  });

  it('steps forward and back, wrapping only when asked', () => {
    const t = [e('a.mp3'), e('b.mp3'), e('c.mp3')];
    expect(nextTrack(t, p('a.mp3'), false)?.name).toBe('b.mp3');
    expect(nextTrack(t, p('c.mp3'), false)).toBeNull();
    expect(nextTrack(t, p('c.mp3'), true)?.name).toBe('a.mp3');
    expect(prevTrack(t, p('a.mp3'), false)).toBeNull();
    expect(prevTrack(t, p('a.mp3'), true)?.name).toBe('c.mp3');
  });
});

describe('settings', () => {
  const reload = () => {
    resetPlaylistSettings();
    flush();
  };
  beforeEach(() => {
    localStorage.clear();
    reload();
  });
  afterEach(() => vi.restoreAllMocks());

  it('defaults to repeat off, shuffle off and autoplay on', () => {
    expect([repeat(), shuffle(), videoAutoplay()]).toEqual(['off', false, true]);
  });

  it('reads the stored repeat, including what the old switch wrote', () => {
    for (const [stored, want] of [
      ['1', 'all'],
      ['0', 'off'],
      ['yes', 'off'],
      ['', 'off'],
      ['all', 'all'],
      ['one', 'one'],
      ['off', 'off'],
    ]) {
      localStorage.setItem('serv:repeat', stored);
      reload();
      expect(repeat(), stored).toBe(want);
      // Reading rewrites nothing.
      expect(localStorage.getItem('serv:repeat')).toBe(stored);
    }
  });

  it('cycles off, all, one', () => {
    const seen: Repeat[] = [];
    for (let i = 0; i < 3; i++) {
      seen.push(cycleRepeat());
      flush();
      expect(repeat()).toBe(seen[i]);
      expect(localStorage.getItem('serv:repeat')).toBe(seen[i]);
    }
    expect(seen).toEqual(['all', 'one', 'off']);
  });

  it('cycles twice before a flush', () => {
    cycleRepeat();
    cycleRepeat();
    flush();
    expect(repeat()).toBe('one');
  });

  it('persists repeat, shuffle and autoplay across a reload', () => {
    setRepeat('all');
    setShuffle(true);
    setVideoAutoplay(false);
    flush();
    expect(localStorage.getItem('serv:repeat')).toBe('all');
    expect(localStorage.getItem('serv:shuffle')).toBe('1');
    expect(localStorage.getItem('serv:autoplay')).toBe('0');
    reload();
    expect([repeat(), shuffle(), videoAutoplay()]).toEqual(['all', true, false]);

    setShuffle(false);
    setVideoAutoplay(true);
    reload();
    expect(localStorage.getItem('serv:shuffle')).toBe('0');
    expect(localStorage.getItem('serv:autoplay')).toBe('1');
    expect([shuffle(), videoAutoplay()]).toEqual([false, true]);
  });

  it('works for the page when storage is blocked', () => {
    const blocked = () => {
      throw new Error('blocked');
    };
    const get = vi.spyOn(Storage.prototype, 'getItem').mockImplementation(blocked);
    const set = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(blocked);
    reload();
    expect([repeat(), shuffle(), videoAutoplay()]).toEqual(['off', false, true]);
    setRepeat('one');
    setShuffle(true);
    setVideoAutoplay(false);
    flush();
    expect([repeat(), shuffle(), videoAutoplay()]).toEqual(['one', true, false]);
    expect(get).toHaveBeenCalled();
    expect(set).toHaveBeenCalled();
  });
});

describe('the end of a file, in folder order', () => {
  const tracks = [e('a.mp3'), e('b.mp3'), e('c.mp3')];
  const end = (current: string, mode: Repeat, advance: boolean, of = tracks) => {
    const o = afterEnd({ tracks: of, current: p(current), repeat: mode, advance, shuffle: null, rng: Math.random });
    if (o.do !== 'go') return o.do;
    expect(o.shuffle).toBeNull();
    return o.to.name;
  };

  it.each<[Repeat, boolean, string[]]>([
    ['off', true, ['b.mp3', 'c.mp3', 'stop']],
    ['all', true, ['b.mp3', 'c.mp3', 'a.mp3']],
    ['one', true, ['replay', 'replay', 'replay']],
    ['off', false, ['stop', 'stop', 'stop']],
    ['all', false, ['stop', 'stop', 'stop']],
    ['one', false, ['replay', 'replay', 'replay']],
  ])('repeat %s, advance %s: first, middle and last', (mode, advance, want) => {
    expect(['a.mp3', 'b.mp3', 'c.mp3'].map((c) => end(c, mode, advance))).toEqual(want);
  });

  it('with one file, stops or plays it again', () => {
    const one = [e('a.mp3')];
    expect(end('a.mp3', 'off', true, one)).toBe('stop');
    expect(end('a.mp3', 'all', true, one)).toBe('replay');
    expect(end('a.mp3', 'one', true, one)).toBe('replay');
    expect(end('a.mp3', 'all', false, one)).toBe('stop');
  });
});

describe('shuffle', () => {
  it.each([1, 2, 5, 50])('plays each of %i files exactly once per pass', (n) => {
    const tracks = list(n);
    const first = tracks[0].path;
    const { played, state, current } = drain(startShuffle(first), tracks, first, seeded(n));
    expect([first, ...played].sort()).toEqual(tracks.map((t) => t.path).sort());
    expect(shuffleNext(state, tracks, current, false, seeded(1)).to).toBeNull();
  });

  it('ends the playlist with the pass', () => {
    const tracks = list(3);
    const first = tracks[0].path;
    const { state, current } = drain(startShuffle(first), tracks, first, seeded(3));
    const o = afterEnd({ tracks, current, repeat: 'off', advance: true, shuffle: state, rng: seeded(1) });
    expect(o).toEqual({ do: 'stop' });
  });

  it('starts a new pass with another file, and the last one can come later in it', () => {
    const tracks = list(4);
    const first = tracks[0].path;
    for (let seed = 0; seed < 200; seed++) {
      const rng = seeded(seed);
      const done = drain(startShuffle(first), tracks, first, rng);
      const o = afterEnd({ tracks, current: done.current, repeat: 'all', advance: true, shuffle: done.state, rng });
      if (o.do !== 'go') throw new Error(o.do);
      expect(o.to.path).not.toBe(done.current);
      expect(o.shuffle?.played).toEqual([o.to.path]);
      const rest = drain(o.shuffle!, tracks, o.to.path, rng);
      expect([o.to.path, ...rest.played].sort()).toEqual(tracks.map((t) => t.path).sort());
    }
  });

  it('replays the only file under repeat all', () => {
    const tracks = list(1);
    const current = tracks[0].path;
    expect(shuffleNext(startShuffle(current), tracks, current, true, seeded(1)).to).toBe(tracks[0]);
    const o = afterEnd({ tracks, current, repeat: 'all', advance: true, shuffle: startShuffle(current), rng: seeded(1) });
    expect(o).toEqual({ do: 'replay' });
  });

  it('walks back through what played, then forward again before drawing', () => {
    const tracks = list(6);
    const rng = seeded(7);
    let current = tracks[0].path;
    let s = startShuffle(current);
    const played = [current];
    for (let i = 0; i < 3; i++) {
      const r = shuffleNext(s, tracks, current, false, rng);
      s = r.state;
      current = r.to!.path;
      played.push(current);
    }

    const back: string[] = [];
    for (let r = shufflePrev(s, tracks); r.to; r = shufflePrev(s, tracks)) {
      s = r.state;
      current = r.to.path;
      back.push(current);
    }
    expect(back).toEqual(played.slice(0, -1).reverse());
    expect(shufflePrev(s, tracks)).toEqual({ to: null, state: s });

    const never = () => {
      throw new Error('drew instead of walking forward');
    };
    for (const want of played.slice(1)) {
      const r = shuffleNext(s, tracks, current, false, never);
      expect(r.to?.path).toBe(want);
      s = r.state;
      current = want;
    }
    const fresh = shuffleNext(s, tracks, current, false, rng);
    expect(played).not.toContain(fresh.to!.path);
  });

  it('has nothing before the first file', () => {
    expect(shufflePrev(startShuffle(p('a.mp3')), [e('a.mp3')]).to).toBeNull();
  });

  it('records a file the user went to, dropping the redo tail', () => {
    const s: Shuffle = { history: [p('a'), p('b'), p('c')], cursor: 0, played: [p('a'), p('b'), p('c')] };
    const tracks = ['a', 'b', 'c', 'd'].map((n) => e(n));
    expect(visit(s, p('d'), tracks)).toEqual({
      history: [p('a'), p('d')],
      cursor: 1,
      played: [p('a'), p('b'), p('c'), p('d')],
    });
    // Going to the file that is already current changes nothing.
    expect(visit(s, p('a'), tracks)).toEqual(s);
  });

  it('starts a new pass when the user goes to a file with every current track played', () => {
    const tracks = ['a', 'b', 'c'].map((n) => e(n));
    const [a, b, c] = tracks.map((t) => t.path);
    const s: Shuffle = { history: [a, b, c], cursor: 2, played: [a, b, c] };
    expect(visit(s, a, tracks)).toEqual({ history: [a, b, c, a], cursor: 3, played: [a] });
    expect(visit(s, c, tracks)).toEqual({ history: [a, b, c], cursor: 2, played: [c] });
    // A track added since is still to be played, so the pass isn't over.
    expect(visit(s, a, [...tracks, e('d')]).played).toEqual([a, b, c]);
    // Nor is it judged without the list.
    expect(visit(s, a, []).played).toEqual([a, b, c]);
  });

  it('keeps a passed-over file out of the history', () => {
    const tracks = [e('a.mp3'), e('b.mp3'), e('c.mp3')];
    const a = p('a.mp3');
    const drawn = shuffleNext(startShuffle(a), tracks, a, false, () => 0);
    expect(drawn.to?.name).toBe('b.mp3');

    let s = passOver(drawn.state, p('b.mp3'));
    expect(s).toEqual({ history: [a], cursor: 0, played: [a, p('b.mp3')], skipped: [p('b.mp3')] });
    const next = shuffleNext(s, tracks, p('b.mp3'), false, () => 0);
    expect(next.to?.name).toBe('c.mp3');
    s = next.state;
    expect(shufflePrev(s, tracks).to?.name).toBe('a.mp3');

    // A file that isn't in the history is only marked.
    const marked = passOver(startShuffle(a), p('b.mp3'));
    expect(marked).toEqual({ history: [a], cursor: 0, played: [a, p('b.mp3')], skipped: [p('b.mp3')] });
  });

  it('does not play a file twice in a row when a new pass draws a file that is passed over', () => {
    const tracks = list(3);
    const broken = tracks[1].path;
    for (let seed = 0; seed < 200; seed++) {
      const rng = seeded(seed);
      let current = tracks[0].path;
      let s = startShuffle(current);
      const heard = [current];
      while (heard.length < 12) {
        const o = afterEnd({ tracks, current, repeat: 'all', advance: true, shuffle: s, rng });
        if (o.do !== 'go') throw new Error(`seed ${seed}: ${o.do}`);
        s = o.shuffle!;
        current = o.to.path;
        if (current === broken) s = passOver(s, current);
        else heard.push(current);
      }
      expect(heard.filter((path, i) => path === heard[i - 1]), `seed ${seed}`).toEqual([]);
    }
  });

  it('plays the last file again when every other file of the new pass is passed over', () => {
    const tracks = list(2);
    const [good, broken] = tracks.map((t) => t.path);
    // A new pass that has passed over the broken file: only the file that just played is left.
    const s = passOver({ history: [good], cursor: 0, played: [] }, broken);
    expect(shuffleNext(s, tracks, broken, true, seeded(1)).to?.path).toBe(good);
  });

  it('tries each unplayable file once before coming back to the only one that plays', () => {
    const tracks = list(5);
    const good = tracks[0].path;
    for (let seed = 0; seed < 200; seed++) {
      const rng = seeded(seed);
      let current = good;
      let s = startShuffle(good);
      const passed: string[] = [];
      do {
        const o = afterEnd({ tracks, current, repeat: 'all', advance: true, shuffle: s, rng });
        if (o.do !== 'go') throw new Error(`seed ${seed}: ${o.do}`);
        s = o.shuffle!;
        current = o.to.path;
        if (current !== good) {
          passed.push(current);
          s = passOver(s, current);
        }
      } while (current !== good && passed.length < 20);
      expect([...passed].sort(), `seed ${seed}`).toEqual(tracks.slice(1).map((t) => t.path));
    }
  });

  it('draws passed-over files again once something has played or the user has moved', () => {
    const [a, b] = list(2).map((t) => t.path);
    const s = passOver(startShuffle(a), b);
    expect(heard(s).skipped).toBeUndefined();
    expect(visit(s, b, []).skipped).toBeUndefined();
  });

  it('never returns a removed file, from the candidates or the history', () => {
    const tracks = list(5);
    const [a, b, c] = tracks.map((t) => t.path);
    const without = tracks.filter((t) => t.path !== b);

    const fresh = drain(startShuffle(a), without, a, seeded(2));
    expect(fresh.played).not.toContain(b);

    const s: Shuffle = { history: [a, b, c], cursor: 2, played: [a, b, c] };
    expect(shufflePrev(s, without).to?.path).toBe(a);
    expect(shuffleNext({ ...s, cursor: 0 }, without, a, false, seeded(1)).to?.path).toBe(c);
  });

  it('does not return the current file left next to itself by a removal', () => {
    const tracks = list(3);
    const [a, b, c] = tracks.map((t) => t.path);
    const without = tracks.filter((t) => t.path !== b);
    const s: Shuffle = { history: [a, b, a], cursor: 0, played: [a, b] };
    expect(shuffleNext(s, without, a, false, seeded(1)).to?.path).toBe(c);
    expect(shufflePrev({ ...s, cursor: 2 }, without).to).toBeNull();
  });

  it('plays a file added in the middle of a pass', () => {
    const tracks = list(3);
    const current = tracks[0].path;
    const r = shuffleNext(startShuffle(current), tracks, current, false, seeded(4));
    const more = [...tracks, e('new.mp3')];
    const rest = drain(r.state, more, r.to!.path, seeded(4));
    expect(rest.played).toContain(p('new.mp3'));
    expect(rest.played).toHaveLength(2);
  });

  it(`keeps the last ${HISTORY_MAX} files of the history`, () => {
    let s = startShuffle(p('0'));
    for (let i = 1; i <= HISTORY_MAX + 20; i++) s = visit(s, p(String(i)), []);
    expect(s.history).toHaveLength(HISTORY_MAX);
    expect(s.cursor).toBe(HISTORY_MAX - 1);
    expect(s.history[s.cursor]).toBe(p(String(HISTORY_MAX + 20)));
    expect(s.history[0]).toBe(p('21'));

    const tracks = list(HISTORY_MAX + 50);
    const full: Shuffle = { history: tracks.slice(0, HISTORY_MAX).map((t) => t.path), cursor: HISTORY_MAX - 1, played: [] };
    const r = shuffleNext(full, tracks, full.history[full.cursor], false, () => 0.999);
    expect(r.state.history).toHaveLength(HISTORY_MAX);
    expect(r.state.history[r.state.cursor]).toBe(r.to!.path);
  });

  it('continues in folder order from the current file once it is off', () => {
    const tracks = [e('a.mp3'), e('b.mp3'), e('c.mp3'), e('d.mp3')];
    const o = afterEnd({
      tracks,
      current: p('c.mp3'),
      repeat: 'off',
      advance: true,
      shuffle: null,
      rng: () => 0,
    });
    expect(o).toEqual({ do: 'go', to: tracks[3], shuffle: null });
  });
});
