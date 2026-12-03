// Persisted video state and the decisions the video viewer makes: playback speed, resume
// positions, the default subtitle track, and when a codec needs the fallback.
import type { Entry, MetaResponse, SubtitleTrack } from '../../api/types';

// ---- speed ----

export const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;
export const SPEED_KEY = 'serv:speed';

export function loadSpeed(): number {
  try {
    const n = Number(localStorage.getItem(SPEED_KEY));
    return (SPEEDS as readonly number[]).includes(n) ? n : 1;
  } catch {
    return 1;
  }
}

export function saveSpeed(s: number) {
  try {
    localStorage.setItem(SPEED_KEY, String(s));
  } catch {
    // storage blocked: the speed lasts for this page only
  }
}

export const speedLabel = (s: number) => `${s}×`;

// ---- resume ----

export const RESUME_PREFIX = 'serv:resume:';
/** Most resume entries kept; saving one more evicts the oldest. */
export const RESUME_MAX = 200;
/** Positions at or under this many seconds start from the beginning. */
export const RESUME_MIN = 10;
/** Past this fraction of the duration the video counts as watched and its entry is cleared. */
export const RESUME_DONE = 0.95;
/** How often, in ms, the position is saved while playing. */
export const RESUME_EVERY = 5000;

interface Saved {
  t: number;
  at: number;
}

/** `serv:resume:<path>:<size>:<mtime>`, so a replaced file doesn't resume. */
export const resumeKey = (e: Pick<Entry, 'path' | 'size' | 'mtime'>) =>
  `${RESUME_PREFIX}${e.path}:${e.size}:${e.mtime}`;

function read(key: string): Saved | null {
  try {
    const v = JSON.parse(localStorage.getItem(key) ?? 'null') as Saved | null;
    return v && typeof v.t === 'number' && Number.isFinite(v.t) ? v : null;
  } catch {
    return null;
  }
}

/** The saved position in seconds, or null. */
export function loadResume(key: string): number | null {
  return read(key)?.t ?? null;
}

export function clearResume(key: string) {
  try {
    localStorage.removeItem(key);
  } catch {
    // storage blocked
  }
}

// Strictly increasing, so entries saved in the same millisecond still have an order.
let lastAt = 0;
function stamp(): number {
  lastAt = Math.max(Date.now(), lastAt + 1);
  return lastAt;
}

/**
 * Saves a position. A time that wouldn't resume (10 s or less) or is past 95% of `duration`
 * clears the entry instead. Keeps at most RESUME_MAX entries, evicting the least recently saved.
 */
export function saveResume(key: string, t: number, duration: number) {
  if (!Number.isFinite(t)) return;
  if (t <= RESUME_MIN || (Number.isFinite(duration) && duration > 0 && t > duration * RESUME_DONE)) {
    clearResume(key);
    return;
  }
  try {
    localStorage.setItem(key, JSON.stringify({ t, at: stamp() }));
    evict();
  } catch {
    // storage full or blocked
  }
}

function evict() {
  const all: { key: string; at: number }[] = [];
  for (let i = 0; i < localStorage.length; i++) {
    const k = localStorage.key(i);
    if (k?.startsWith(RESUME_PREFIX)) all.push({ key: k, at: read(k)?.at ?? 0 });
  }
  if (all.length <= RESUME_MAX) return;
  all.sort((a, b) => a.at - b.at);
  for (const { key } of all.slice(0, all.length - RESUME_MAX)) localStorage.removeItem(key);
}

/** `0:38`, `12:05`, `1:02:09`. */
export function formatTime(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
}

// ---- subtitles ----

/**
 * The track whose lang matches the browser language: an exact tag first (`pt-PT`), then the
 * primary subtag (`pt`). None when nothing matches.
 */
export function defaultTrack(tracks: SubtitleTrack[], language: string | undefined): number {
  if (!language) return -1;
  const want = language.toLowerCase();
  const primary = want.split('-')[0];
  const langs = tracks.map((t) => t.lang?.toLowerCase() ?? null);
  const exact = langs.indexOf(want);
  if (exact >= 0) return exact;
  return langs.findIndex((l) => l != null && l.split('-')[0] === primary);
}

// ---- codec fallback ----

const HEVC = /^(hevc|h\.?265|hvc1|hev1)$/i;

/**
 * Full HEVC codec strings to probe. Browsers answer '' for a bare `hvc1` even when they decode
 * HEVC, so each probe names a profile and level: Main and Main 10, level 3.1, both sample-entry tags.
 */
export const HEVC_PROBES = [
  'video/mp4; codecs="hvc1.1.6.L93.B0"',
  'video/mp4; codecs="hev1.1.6.L93.B0"',
  'video/mp4; codecs="hvc1.2.4.L93.B0"',
  'video/mp4; codecs="hev1.2.4.L93.B0"',
];

/** Why the browser can't play an HEVC file, or null when it can or the codec isn't HEVC. */
export function hevcFallback(meta: MetaResponse | null, canPlay: (type: string) => string): string | null {
  const codec = meta?.video?.codec;
  if (!codec || !HEVC.test(codec)) return null;
  return HEVC_PROBES.every((t) => canPlay(t) === '') ? "This browser can't play HEVC (H.265) video" : null;
}

/** Containers that browsers often can't open; an error on one shows the fallback with its name. */
export function isRiskyContainer(name: string): boolean {
  return /\.(mkv|avi)$/i.test(name);
}
