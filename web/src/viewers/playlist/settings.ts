/** The playlist settings, remembered in the browser. */
import { createSignal } from 'solid-js';
import type { Repeat } from './order';

const REPEAT_KEY = 'serv:repeat';
const SHUFFLE_KEY = 'serv:shuffle';
const AUTOPLAY_KEY = 'serv:autoplay';

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // storage blocked: the setting lasts for this page only
  }
}

function loadRepeat(): Repeat {
  const v = read(REPEAT_KEY);
  // '1' is what the old repeat-all switch stored.
  if (v === 'all' || v === '1') return 'all';
  return v === 'one' ? 'one' : 'off';
}

const loadShuffle = () => read(SHUFFLE_KEY) === '1';
const loadAutoplay = () => read(AUTOPLAY_KEY) !== '0';

const [repeat, setRepeatSignal] = createSignal<Repeat>(loadRepeat(), { ownedWrite: true });
const [shuffle, setShuffleSignal] = createSignal(loadShuffle(), { ownedWrite: true });
const [videoAutoplay, setAutoplaySignal] = createSignal(loadAutoplay(), { ownedWrite: true });
export { repeat, shuffle, videoAutoplay };

export function setRepeat(r: Repeat) {
  setRepeatSignal(r);
  write(REPEAT_KEY, r);
}

const CYCLE: Record<Repeat, Repeat> = { off: 'all', all: 'one', one: 'off' };

/** off, all, one, off. Returns the new value, which `repeat()` only reports after a flush. */
export function cycleRepeat(): Repeat {
  const next = setRepeatSignal((r) => CYCLE[r]);
  write(REPEAT_KEY, next);
  return next;
}

export function setShuffle(on: boolean) {
  setShuffleSignal(on);
  write(SHUFFLE_KEY, on ? '1' : '0');
}

export function setVideoAutoplay(on: boolean) {
  setAutoplaySignal(on);
  write(AUTOPLAY_KEY, on ? '1' : '0');
}

/** Test hook: re-reads the persisted settings. */
export function resetPlaylistSettings() {
  setRepeatSignal(loadRepeat());
  setShuffleSignal(loadShuffle());
  setAutoplaySignal(loadAutoplay());
}
