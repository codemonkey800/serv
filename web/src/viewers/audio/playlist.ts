import { createSignal } from 'solid-js';
import type { Entry } from '../../api/types';
import { extOf, kindOf } from '../../viewer/kind';

/** The audio files among the siblings, in the siblings' order. */
export function audioTracks(siblings: Entry[]): Entry[] {
  return siblings.filter((e) => !e.isDir && e.kind === 'audio');
}

const COVER_NAMES = new Set(['cover', 'folder', 'front']);

/** The first entry named cover, folder or front (any case) with an image extension. */
export function findCover(entries: Entry[]): Entry | null {
  for (const e of entries) {
    if (e.isDir) continue;
    const ext = extOf(e.name);
    if (!ext) continue;
    const stem = e.name.slice(0, -(ext.length + 1)).toLowerCase();
    if (COVER_NAMES.has(stem) && kindOf(e.name) === 'image') return e;
  }
  return null;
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

/** A track's display title: its name without the extension. */
export function trackTitle(e: Entry): string {
  const ext = extOf(e.name);
  return ext && e.name.length > ext.length + 1 ? e.name.slice(0, -(ext.length + 1)) : e.name;
}

// ---- repeat-all, persisted ----

const REPEAT_KEY = 'serv:repeat';

function loadRepeat(): boolean {
  try {
    return localStorage.getItem(REPEAT_KEY) === '1';
  } catch {
    return false;
  }
}

const [repeatAll, setRepeatSignal] = createSignal(loadRepeat(), { ownedWrite: true });
export { repeatAll };

export function setRepeatAll(on: boolean) {
  setRepeatSignal(on);
  try {
    localStorage.setItem(REPEAT_KEY, on ? '1' : '0');
  } catch {
    // storage blocked: the setting lasts for this page only
  }
}

/** Test hook: re-reads the persisted toggle and clears the pending autoplay. */
export function resetAudio() {
  setRepeatSignal(loadRepeat());
  resume.pending = false;
}

/** Set when the next track should start playing as soon as it loads. Survives a remount. */
export const resume = { pending: false };
