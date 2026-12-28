/** Playlist order: which file plays next. Pure, with no Solid and no DOM. */
import type { Entry } from '../../api/types';

export type Repeat = 'off' | 'all' | 'one';

/** The files of `kind` among the siblings, in the siblings' order. Folders never count. */
export function mediaTracks(siblings: Entry[], kind: 'audio' | 'video'): Entry[] {
  return siblings.filter((e) => !e.isDir && e.kind === kind);
}

/**
 * The track after `current`. At the last track it wraps when `wrap` is set, else it's null.
 * A current file missing from the list starts at the first track.
 */
export function nextTrack(tracks: Entry[], current: string, wrap: boolean): Entry | null {
  if (!tracks.length) return null;
  const i = tracks.findIndex((e) => e.path === current);
  if (i < 0) return tracks[0];
  if (i + 1 < tracks.length) return tracks[i + 1];
  return wrap ? tracks[0] : null;
}

/** The track before `current`, wrapping like `nextTrack`. */
export function prevTrack(tracks: Entry[], current: string, wrap: boolean): Entry | null {
  if (!tracks.length) return null;
  const i = tracks.findIndex((e) => e.path === current);
  if (i < 0) return tracks[0];
  if (i > 0) return tracks[i - 1];
  return wrap ? tracks[tracks.length - 1] : null;
}

// ---- shuffle ----

/** One shuffle session. Paths, not entries, so a refreshed listing needs no repair. */
export interface Shuffle {
  /** What actually played, oldest first, at most `HISTORY_MAX`. */
  history: string[];
  /** The index of the current file in `history`; -1 when nothing is left in it. */
  cursor: number;
  /** Played or passed over in the current pass, the current file included. */
  played: string[];
  /** Passed over since something last played. A new pass doesn't try them again until then. */
  skipped?: string[];
}

export const HISTORY_MAX = 200;

const mark = (played: string[], path: string) => (played.includes(path) ? played : [...played, path]);

/** `s` with `path` as the new current file: the redo tail is dropped and `path` appended. */
function append(s: Shuffle, path: string, played: string[]): Shuffle {
  const history = [...s.history.slice(0, s.cursor + 1), path].slice(-HISTORY_MAX);
  return { ...s, history, cursor: history.length - 1, played: mark(played, path) };
}

export function startShuffle(current: string): Shuffle {
  return { history: [current], cursor: 0, played: [current] };
}

/** Something played, so the files passed over may be drawn again. */
export function heard(s: Shuffle): Shuffle {
  return s.skipped ? { ...s, skipped: undefined } : s;
}

/**
 * A file the user went to themselves: drops the redo tail, appends, marks played. Once every one of
 * `tracks` has played, it starts a new pass with only `path` in it, and `history` carries on. An
 * empty `tracks` stands for a list that isn't known, which leaves the pass as it is.
 */
export function visit(s: Shuffle, path: string, tracks: Entry[]): Shuffle {
  const from = heard(s);
  const done = new Set(from.played);
  const usedUp = tracks.length > 0 && tracks.every((e) => done.has(e.path));
  const played = usedUp ? [] : from.played;
  if (from.history[from.cursor] === path) return { ...from, played: mark(played, path) };
  return append(from, path, played);
}

/** A file passed over because it can't play: marked played, kept out of `history`. */
export function passOver(s: Shuffle, path: string): Shuffle {
  const played = mark(s.played, path);
  const skipped = mark(s.skipped ?? [], path);
  // Drawing the file put it in the history; take it out again.
  if (s.history[s.cursor] !== path) return { ...s, played, skipped };
  return { history: s.history.filter((_, i) => i !== s.cursor), cursor: s.cursor - 1, played, skipped };
}

/**
 * The next file under shuffle. Walks the redo tail first; otherwise draws from the tracks not in
 * `played`. With none left: null unless `wrap`, which starts a new pass that doesn't begin with
 * `current` or with the file that played last (when there is another track).
 */
export function shuffleNext(
  s: Shuffle,
  tracks: Entry[],
  current: string,
  wrap: boolean,
  rng: () => number,
): { to: Entry | null; state: Shuffle } {
  const byPath = new Map(tracks.map((e) => [e.path, e]));
  for (let i = s.cursor + 1; i < s.history.length; i++) {
    const to = byPath.get(s.history[i]);
    // Removed files can leave `current` next to itself in the history; step over it.
    if (to && to.path !== current) return { to, state: { ...s, cursor: i, played: mark(s.played, to.path) } };
  }

  const draw = (from: Entry[], played: string[]) => {
    const to = from[Math.floor(rng() * from.length)];
    return { to, state: append(s, to.path, played) };
  };
  const others = tracks.filter((e) => e.path !== current);
  /** `from` without the files `drop` names, unless that leaves nothing. */
  const without = (from: Entry[], drop: (path: string) => boolean) => {
    const rest = from.filter((e) => !drop(e.path));
    return rest.length ? rest : from;
  };
  // A new pass has nothing in `played` to hold back the files just passed over, or the file that
  // played last, which isn't `current` once `current` has been passed over. The first go before
  // the second: the last file is the one to repeat when nothing else can play.
  const choose = (from: Entry[]) =>
    without(
      without(from, (path) => !!s.skipped?.includes(path)),
      (path) => path === s.history[s.cursor],
    );
  const done = new Set(s.played);
  const unplayed = others.filter((e) => !done.has(e.path));
  if (unplayed.length) return draw(choose(unplayed), s.played);
  if (!wrap) return { to: null, state: s };
  if (others.length) return draw(choose(others), []);
  return { to: tracks[0] ?? null, state: s };
}

/** One step back through `history`, skipping paths no longer in `tracks`. Null at the start. */
export function shufflePrev(s: Shuffle, tracks: Entry[]): { to: Entry | null; state: Shuffle } {
  const byPath = new Map(tracks.map((e) => [e.path, e]));
  for (let i = s.cursor - 1; i >= 0; i--) {
    const to = byPath.get(s.history[i]);
    if (to && to.path !== s.history[s.cursor]) {
      return { to, state: { ...s, cursor: i, played: mark(s.played, to.path) } };
    }
  }
  return { to: null, state: s };
}

// ---- the end of a file ----

export type Outcome = { do: 'stop' } | { do: 'replay' } | { do: 'go'; to: Entry; shuffle: Shuffle | null };

/** What happens when the current file ends. `advance` is false for video with autoplay off. */
export function afterEnd(o: {
  tracks: Entry[];
  current: string;
  repeat: Repeat;
  advance: boolean;
  shuffle: Shuffle | null;
  rng: () => number;
}): Outcome {
  if (o.repeat === 'one') return { do: 'replay' };
  if (!o.advance) return { do: 'stop' };
  const wrap = o.repeat === 'all';
  const { to, state } = o.shuffle
    ? shuffleNext(o.shuffle, o.tracks, o.current, wrap, o.rng)
    : { to: nextTrack(o.tracks, o.current, wrap), state: null };
  if (!to) return { do: 'stop' };
  if (to.path === o.current) return { do: 'replay' };
  return { do: 'go', to, shuffle: state };
}
