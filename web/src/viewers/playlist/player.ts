/**
 * The folder as a playlist: the controller the audio and video viewers call, and the Media Session
 * wiring they share. The order itself is in order.ts, the settings in settings.ts.
 */
import { createEffect, createMemo, onCleanup, untrack, type Accessor } from 'solid-js';
import type { Entry } from '../../api/types';
import { entry as zipEntryParam, navigate, path as routePath, viewUrl } from '../../app/router';
import { useShortcut } from '../../lib/keys';
import { toast } from '../../lib/toast';
import type { ViewerProps } from '../types';
import { REPEAT_LABEL } from './controls';
import {
  afterEnd,
  heard,
  mediaTracks,
  nextTrack,
  passOver,
  prevTrack,
  shuffleNext,
  shufflePrev,
  startShuffle,
  visit,
  type Shuffle,
} from './order';
import { cycleRepeat, repeat, resetPlaylistSettings, setShuffle, shuffle } from './settings';

/** How long the toast for the `r` and `s` keys stays, in ms. */
const KEY_TOAST_MS = 1500;

/**
 * What outlives a viewer: module-level, so the shuffle pass survives navigation and leaving to a
 * file of another kind and back.
 */
interface Session {
  /** Kind, archive and folder. A different scope starts a new session. */
  scope: string;
  /** Null while shuffle is off. */
  shuffle: Shuffle | null;
  /** The path this module just navigated to. Any other new path is the user's move. */
  expect: string | null;
  /** The path that must start playing once it is the current file. */
  play: string | null;
  /**
   * The path the playlist reached by itself (`ended` or a skip) and that hasn't started playing.
   * A path, not a flag, so it is already false for any other file the user goes to.
   */
  auto: string | null;
  /** The file whose end stopped the playlist, until something plays. */
  over: string | null;
  /** Unplayable files passed over since something last played. */
  skips: number;
}

let session: Session | null = null;

/** Test hook: clears the session and re-reads the settings. */
export function resetPlaylist() {
  session = null;
  resetPlaylistSettings();
}

/** Viewer URL of a sibling, inside the archive when the current file is a zip entry. */
function trackUrl(e: Entry): string {
  return zipEntryParam() != null ? viewUrl(routePath(), e.path) : viewUrl(e.path);
}

export interface PlaylistOptions {
  kind: 'audio' | 'video';
  /** The viewer's props, read reactively. */
  props: ViewerProps;
  /** The live element; undefined or null while there is none to play (the video fallback). */
  media: () => HTMLMediaElement | null | undefined;
  /** Whether the end of a file leads to the next one. */
  advance: () => boolean;
  /** Runs before the current file is played again from the start. */
  onReplay?: () => void;
  /** `play()` was refused: the file stays loaded and paused. */
  onBlocked?: () => void;
  rng?: () => number;
}

export interface Playlist {
  /** The folder's files of this kind, in the folder's order. */
  tracks: Accessor<Entry[]>;
  /** The current file's place in `tracks`; -1 when it isn't listed. */
  index: Accessor<number>;
  next(): void;
  prev(): void;
  /** A track the user picked. */
  goTo(e: Entry | null): void;
  /** The element's `ended`. */
  ended(): void;
  /** The element's `playing`. */
  started(): void;
  /** Whether the current file, which can't be played, may be passed over. Safe in a memo. */
  canSkip(): boolean;
  /** Passes over the current file. False when it stays the current one. */
  skip(): boolean;
  /** The playlist has stopped on the current file, which can't be played: it stays there. */
  halt(): void;
  trackUrl(e: Entry): string;
}

/**
 * The current folder's playlist for one media viewer. Call it from the viewer component: it
 * registers the `n`, `p`, `r` and `s` keys and follows `props` until the component is disposed.
 */
export function createPlaylist(o: PlaylistOptions): Playlist {
  const rng = o.rng ?? (() => Math.random());

  const current = createMemo(() => o.props.entry.path);
  const tracks = createMemo(() => mediaTracks(o.props.siblings, o.kind));
  const index = createMemo(() => tracks().findIndex((e) => e.path === current()));

  const scopeOf = (file: string) => {
    const archive = zipEntryParam() != null ? routePath() : '';
    return [o.kind, archive, file.slice(0, file.lastIndexOf('/') + 1)].join('\n');
  };
  /** The current file, read without tracking. */
  const here = () => untrack(() => o.props.entry.path);
  /** The tracks, read without tracking; none while the listing is still on its way. */
  const listed = () => untrack(() => (o.props.pending ? [] : tracks()));
  /** The session of the current file's folder, started here if the folder is new. */
  const ensure = (): Session =>
    untrack(() => {
      const file = o.props.entry.path;
      const scope = scopeOf(file);
      if (session?.scope !== scope) {
        const fresh = shuffle() ? startShuffle(file) : null;
        session = { scope, shuffle: fresh, expect: file, play: null, auto: null, over: null, skips: 0 };
      }
      return session;
    });

  // A path this module didn't ask for is the user's move.
  createEffect(
    // `pending` too: whether a shuffle pass is used up can only be told once the listing is in.
    () => ({ file: current(), scope: scopeOf(current()), pending: !!o.props.pending }),
    ({ file }) => {
      const s = ensure();
      if (s.expect !== file) {
        s.auto = null;
        s.play = null;
        if (s.shuffle) s.shuffle = visit(s.shuffle, file, listed());
      }
      s.expect = null;
    },
  );

  createEffect(shuffle, (on) => {
    const s = ensure();
    if (!on) s.shuffle = null;
    else s.shuffle ??= startShuffle(here());
  });

  const start = (el: HTMLMediaElement) => {
    const file = here();
    el.play()?.catch((err: unknown) => {
      const name = (err as { name?: string } | null)?.name;
      // AbortError: a new src or a pause replaced this request.
      if (name === 'AbortError' || here() !== file) return;
      // NotSupportedError is an unplayable file, which may still be passed over. Anything else is
      // the browser refusing to play, which is no reason to move on.
      if (name !== 'NotSupportedError' && session) session.auto = null;
      o.onBlocked?.();
    });
  };

  // A file reached by the playlist, or picked while playing, starts as soon as it's set.
  createEffect(
    () => o.props.src,
    () => {
      const s = ensure();
      if (s.play !== here()) return;
      const el = untrack(o.media);
      if (!el) return;
      s.play = null;
      start(el);
    },
  );

  // Leaving to a file of another kind: what was about to happen to this one no longer should.
  onCleanup(() => {
    if (!session || session.expect != null) return;
    session.auto = null;
    session.play = null;
  });

  // ---- moving ----
  const restart = () => {
    const el = o.media();
    if (el) el.currentTime = 0;
  };
  /** A move the user asked for. It keeps playing if the file was playing. */
  const move = (to: Entry | null) => {
    const s = ensure();
    if (!to || to.path === here()) {
      restart();
      return;
    }
    const el = o.media();
    s.expect = to.path;
    s.auto = null;
    s.play = el && !el.paused ? to.path : null;
    navigate(trackUrl(to));
  };
  const next = () => {
    const s = ensure();
    if (!s.shuffle) {
      move(nextTrack(untrack(tracks), here(), true));
      return;
    }
    const r = shuffleNext(s.shuffle, untrack(tracks), here(), true, rng);
    s.shuffle = r.state;
    move(r.to);
  };
  const prev = () => {
    const s = ensure();
    if (!s.shuffle) {
      move(prevTrack(untrack(tracks), here(), true));
      return;
    }
    const r = shufflePrev(s.shuffle, untrack(tracks));
    s.shuffle = r.state;
    move(r.to);
  };
  const goTo = (e: Entry | null) => {
    if (!e) return;
    const s = ensure();
    if (s.shuffle && e.path !== here()) s.shuffle = visit(s.shuffle, e.path, listed());
    move(e);
  };

  // ---- the end of a file, and files that can't play ----
  /** Goes to a file the playlist picked by itself, to be played once it's set. */
  const advanceTo = (s: Session, to: Entry, state: Shuffle | null) => {
    s.shuffle = state;
    s.auto = s.play = s.expect = to.path;
  };
  const ended = () => {
    const s = ensure();
    const file = here();
    const list = untrack(tracks);
    const out = afterEnd({
      tracks: list,
      current: file,
      repeat: untrack(repeat),
      advance: untrack(o.advance),
      shuffle: s.shuffle,
      rng,
    });
    if (out.do === 'stop') {
      s.over = file;
      return;
    }
    if (out.do === 'replay') {
      o.onReplay?.();
      const el = o.media();
      if (el) {
        el.currentTime = 0;
        start(el);
      }
      return;
    }
    advanceTo(s, out.to, out.shuffle);
    // The frame steps through every sibling unless same-type is on. When its next file is the next
    // track, it does the stepping; otherwise this skips the other files itself.
    const sibs = untrack(() => o.props.siblings);
    const i = sibs.findIndex((e) => e.path === file);
    const frameNext = i >= 0 && sibs.length > 1 ? sibs[(i + 1) % sibs.length] : null;
    if (!out.shuffle && frameNext?.path === out.to.path) o.props.onEnded();
    else navigate(trackUrl(out.to));
  };
  const started = () => {
    const s = ensure();
    s.skips = 0;
    s.auto = null;
    // Playing the file the playlist stopped on is going to it again.
    if (s.shuffle) s.shuffle = s.over === here() ? visit(s.shuffle, here(), listed()) : heard(s.shuffle);
    s.over = null;
  };

  /** Where passing over `file` leads. Repeat one counts as off: it can't be reached by itself. */
  const pastUnplayable = (s: Session, file: string, draw: () => number) =>
    afterEnd({
      tracks: tracks(),
      current: file,
      repeat: repeat() === 'all' ? 'all' : 'off',
      advance: true,
      shuffle: s.shuffle && passOver(s.shuffle, file),
      rng: draw,
    });
  const canSkip = () => {
    const file = o.props.entry.path;
    const s = session;
    if (!s || s.auto !== file || !o.advance() || s.skips >= tracks().length) return false;
    // Only whether there is a next file matters here, so no random draw is used up.
    return pastUnplayable(s, file, () => 0).do === 'go';
  };
  const skip = () => {
    const s = ensure();
    const out = untrack(() => pastUnplayable(s, o.props.entry.path, rng));
    if (out.do !== 'go') return false;
    const before = { ...s };
    const url = location.href;
    s.skips++;
    advanceTo(s, out.to, out.shuffle);
    try {
      // Replaced, so that Back doesn't land on the file that was passed over.
      navigate(trackUrl(out.to), { replace: true });
    } catch {
      // Some browsers throw after many history calls in a short time, as in a long run of skips.
    }
    if (location.href !== url) return true;
    // Refused, so the same file is still shown.
    Object.assign(s, before);
    return false;
  };
  const halt = () => {
    const s = ensure();
    s.auto = s.play = null;
  };

  // ---- keys ----
  const keyToast = (message: string) => toast(message, { timeout: KEY_TOAST_MS });
  useShortcut('n', next, { scope: 'viewer' });
  useShortcut('p', prev, { scope: 'viewer' });
  // The signals only report a new value after a flush, so the toasts use the value being set.
  useShortcut('r', () => keyToast(REPEAT_LABEL[cycleRepeat()]), { scope: 'viewer' });
  useShortcut(
    's',
    () => {
      const on = !shuffle();
      setShuffle(on);
      keyToast(on ? 'Shuffle on' : 'Shuffle off');
    },
    { scope: 'viewer' },
  );

  return { tracks, index, next, prev, goTo, ended, started, canSkip, skip, halt, trackUrl };
}

export interface MediaSessionOptions {
  prev: () => void;
  next: () => void;
  play: () => void;
  pause: () => void;
  /** What the lock screen and the OS media controls show, read reactively. */
  metadata: () => { title: string; album: string; artwork: MediaImage[] };
}

/** The `useMediaSession` call the OS media controls belong to: the latest one still alive. */
let mediaOwner: object | null = null;

/**
 * Media Session: metadata and controls for the OS, until the calling component is disposed or a
 * later call takes them over.
 */
export function useMediaSession(o: MediaSessionOptions) {
  const media = typeof navigator !== 'undefined' ? navigator.mediaSession : undefined;
  if (!media) return;
  const owner = (mediaOwner = {});
  const handlers: [MediaSessionAction, MediaSessionActionHandler][] = [
    ['previoustrack', () => o.prev()],
    ['nexttrack', () => o.next()],
    ['play', () => o.play()],
    ['pause', () => o.pause()],
  ];
  for (const [action, handler] of handlers) {
    try {
      media.setActionHandler(action, handler);
    } catch {
      // the browser doesn't support this action
    }
  }
  onCleanup(() => {
    // Stepping between audio and video sets up the next viewer before this one is disposed.
    if (mediaOwner !== owner) return;
    mediaOwner = null;
    for (const [action] of handlers) {
      try {
        media.setActionHandler(action, null);
      } catch {
        // unsupported action
      }
    }
    media.metadata = null;
  });
  createEffect(o.metadata, (m) => {
    if (typeof MediaMetadata !== 'undefined') media.metadata = new MediaMetadata(m);
  });
}
