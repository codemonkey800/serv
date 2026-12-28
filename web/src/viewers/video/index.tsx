import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, untrack } from 'solid-js';
import { meta as fetchMeta, subtitles as fetchSubtitles } from '../../api/client';
import type { MetaResponse, SubtitleTrack } from '../../api/types';
import { isServUrl } from '../../app/prefix';
import { Icon } from '../../lib/icons';
import { useShortcut } from '../../lib/keys';
import Fallback from '../fallback';
import { AutoplayButton, RepeatButton, ShuffleButton } from '../playlist/controls';
import { IconNext, IconPrev } from '../playlist/icons';
import { createPlaylist, useMediaSession } from '../playlist/player';
import { videoAutoplay } from '../playlist/settings';
import type { Entry, ViewerProps } from '../types';
import { IconCc, IconFit, IconPip } from './icons';
import {
  RESUME_DONE,
  RESUME_EVERY,
  RESUME_MIN,
  SPEEDS,
  clearResume,
  defaultTrack,
  formatTime,
  hevcFallback,
  isRiskyContainer,
  loadResume,
  loadSpeed,
  resumeKey,
  saveResume,
  saveSpeed,
  speedLabel,
} from './state';
import './video.css';

/** What to call a file's format in the "can't play" message: `MKV (video/x-matroska)`. */
export function formatName(e: Entry): string {
  const i = e.name.lastIndexOf('.');
  const ext = i > 0 ? e.name.slice(i + 1).toUpperCase() : '';
  const mime = e.mime && e.mime !== 'application/octet-stream' ? e.mime : '';
  if (ext && mime) return `${ext} (${mime})`;
  return ext || mime || 'this file';
}

/** Seconds Shift+←/→ seek by. */
export const SEEK_STEP = 5;
/** How long the resume toast stays, in ms. */
export const RESUME_TOAST_MS = 8000;

const ab = (b: boolean) => (b ? 'true' : 'false');
const baseName = (p: string) => p.slice(p.lastIndexOf('/') + 1);
const DESKTOP = 'A desktop player such as VLC can play it once downloaded.';

interface Reason {
  reason: string;
  detail?: string;
}

/**
 * Video viewer with the folder as its playlist: native controls plus sidecar subtitles, a speed
 * menu, fullscreen, picture-in-picture, resume position and keyboard shortcuts. Falls back when the
 * browser can't play the codec or container.
 */
export default function VideoViewer(props: ViewerProps) {
  let video: HTMLVideoElement | undefined;
  let wrap: HTMLDivElement | undefined;
  let bar: HTMLDivElement | undefined;
  const probe = document.createElement('video');

  // Zip entries and other /__serv/ byte routes have no sidecars or metadata to ask for.
  const isRaw = () => !isServUrl(props.src);

  // ---- metadata and subtitles, per file ----
  // Kept with the src it answers for: the reset below is an effect, so the first render of the next
  // file still sees the last answer, and must not judge that file by it.
  const [answer, setAnswer] = createSignal<{ src: string; meta: MetaResponse } | null>(null, { ownedWrite: true });
  const info = () => {
    const a = answer();
    return a?.src === props.src ? a.meta : null;
  };
  const [tracks, setTracks] = createSignal<SubtitleTrack[]>([], { ownedWrite: true });
  const [defIdx, setDefIdx] = createSignal(-1, { ownedWrite: true });
  const [sel, setSel] = createSignal(-1, { ownedWrite: true });
  // `playing` can beat the metadata that rules a file out: a browser without HEVC plays such a
  // file's sound and no picture. So the playlist hears of it only once the answer is in.
  let asking: string | null = null; // The src whose metadata is still on the way.
  let heard: string | null = null; // That src, once it has sent `playing`.
  // The src that couldn't be passed over, because the browser refused the move.
  const [stuck, setStuck] = createSignal<string | null>(null, { ownedWrite: true });

  createEffect(
    () => props.src,
    (src) => {
      setAnswer(null);
      setTracks([]);
      setDefIdx(-1);
      setSel(-1);
      setStuck(null);
      asking = heard = null;
      if (isServUrl(src)) return;
      const path = untrack(() => props.entry.path);
      const ctrl = new AbortController();
      fetchSubtitles(path, ctrl.signal).then(
        (r) => {
          if (ctrl.signal.aborted) return;
          const ts = Array.isArray(r?.tracks) ? r.tracks : [];
          const d = defaultTrack(ts, navigator.language);
          setTracks(ts);
          setDefIdx(d);
          setSel(d);
        },
        () => {},
      );
      asking = src;
      const answered = (m: MetaResponse | null) => {
        if (ctrl.signal.aborted) return;
        asking = null;
        if (m) setAnswer({ src, meta: m });
        if (heard === src && !hevcFallback(m, (t) => probe.canPlayType(t))) pl.started();
      };
      fetchMeta(path, ctrl.signal).then(answered, () => answered(null));
      return () => ctrl.abort();
    },
  );

  // Show the chosen track and disable the rest. Chrome runs its own automatic selection when
  // tracks are added and when metadata loads, so the modes are applied again at those points.
  const applyModes = (s = untrack(sel)) => {
    video?.querySelectorAll('track').forEach((el, i) => {
      const t = (el as HTMLTrackElement).track;
      if (t) t.mode = i === s ? 'showing' : 'disabled';
    });
  };
  const onAddTrack = () => setTimeout(() => applyModes(), 0);
  createEffect(
    () => ({ n: tracks().length, s: sel() }),
    ({ s }) => applyModes(s),
  );

  // ---- fallback ----
  // The src that fired `error`, so the next file gets a fresh try.
  const [failed, setFailed] = createSignal<string | null>(null, { ownedWrite: true });
  const fallback = createMemo<Reason | null>(() => {
    const e = props.entry;
    const cantPlay = `This browser can't play ${formatName(e)}`;
    if (failed() === props.src) {
      if (!isRiskyContainer(e.name)) return { reason: cantPlay };
      const codec = info()?.video?.codec;
      return {
        reason: cantPlay,
        detail: codec
          ? `It holds ${codec} video, which this browser couldn't decode. ${DESKTOP}`
          : `This browser couldn't open the file. ${DESKTOP}`,
      };
    }
    const hevc = hevcFallback(info(), (t) => probe.canPlayType(t));
    if (hevc) return { reason: hevc, detail: DESKTOP };
    // MKV and AVI often play even when canPlayType says no, so those are tried and judged by `error`.
    if (!isRiskyContainer(e.name) && e.mime && probe.canPlayType(e.mime) === '') return { reason: cantPlay };
    return null;
  });

  // ---- speed ----
  const [speed, setSpeedSignal] = createSignal(loadSpeed(), { ownedWrite: true });
  // Writes are batched, so a just-set speed is passed in rather than read back.
  const applySpeed = (s = untrack(speed)) => {
    if (!video) return;
    video.defaultPlaybackRate = s;
    video.playbackRate = s;
  };
  const setSpeed = (s: number) => {
    setSpeedSignal(s);
    saveSpeed(s);
    applySpeed(s);
  };

  // ---- resume ----
  // A synthesized entry (listing not loaded yet) has no size or mtime, so it gets no key.
  const key = () => (props.entry.size > 0 || props.entry.mtime > 0 ? resumeKey(props.entry) : null);
  const [resumeAt, setResumeAt] = createSignal<number | null>(null, { ownedWrite: true });
  let toastTimer: ReturnType<typeof setTimeout> | undefined;
  let pendingSeek: (() => void) | null = null;
  let checkedSrc: string | null = null;
  // The src the per-file state below was last reset for.
  let resetSrc: string | null = null;
  // Last position seen, so leaving a file mid-play still saves it.
  let last: { src: string; key: string; t: number; dur: number } | null = null;

  const save = () => {
    const k = untrack(key);
    // Until the saved position is applied, the element's time (0) would overwrite it.
    if (!k || !video || pendingSeek) return;
    saveResume(k, video.currentTime, video.duration);
  };
  const hideToast = () => {
    clearTimeout(toastTimer);
    setResumeAt(null);
  };
  const forgetResume = () => {
    const k = untrack(key);
    if (k) clearResume(k);
    last = null;
  };
  const startOver = () => {
    forgetResume();
    if (video) video.currentTime = 0;
    hideToast();
  };

  createEffect(
    () => ({ src: props.src, k: key() }),
    ({ src, k }) => {
      // Reset here, not in another effect's cleanup: Solid 2 runs each cleanup right before its
      // own effect body, in creation order, so a later effect's cleanup would undo this one.
      if (resetSrc !== src) {
        resetSrc = src;
        pendingSeek = null;
        hideToast();
      }
      if (!k || checkedSrc === src) return;
      checkedSrc = src;
      const t = loadResume(k);
      if (t == null || t <= RESUME_MIN) return;
      const apply = () => {
        const v = video;
        if (!v) return;
        const d = v.duration;
        if (Number.isFinite(d) && d > 0 && t > d * RESUME_DONE) {
          clearResume(k);
          return;
        }
        v.currentTime = t;
        clearTimeout(toastTimer);
        setResumeAt(t);
        toastTimer = setTimeout(() => setResumeAt(null), RESUME_TOAST_MS);
      };
      if (video && video.readyState >= 1) apply();
      else pendingSeek = apply;
    },
  );

  createEffect(
    () => props.src,
    (src) => {
      const timer = setInterval(() => {
        if (video && !video.paused && !video.ended) save();
      }, RESUME_EVERY);
      return () => {
        clearInterval(timer);
        const l = last;
        last = null;
        if (l && l.src === src) saveResume(l.key, l.t, l.dur);
      };
    },
  );

  const onPageHide = () => save();
  window.addEventListener('pagehide', onPageHide);
  onCleanup(() => {
    window.removeEventListener('pagehide', onPageHide);
    clearTimeout(toastTimer);
  });

  const onTimeUpdate = () => {
    const k = untrack(key);
    if (k && video && !pendingSeek) last = { src: props.src, key: k, t: video.currentTime, dur: video.duration };
  };
  const onLoadedMetadata = () => {
    applySpeed(untrack(speed));
    applyModes();
    const p = pendingSeek;
    pendingSeek = null;
    p?.();
  };

  // ---- playlist ----
  const live = () => (video && video.isConnected && !untrack(fallback) ? video : null);
  const pl = createPlaylist({
    kind: 'video',
    props,
    media: live,
    advance: videoAutoplay,
    onReplay: forgetResume,
  });
  const onPlaying = () => {
    if (asking === props.src) heard = props.src;
    else pl.started();
  };
  const onError = () => {
    // It did play, whatever the metadata turns out to say.
    if (heard === props.src) pl.started();
    setFailed(props.src);
  };
  const onEnded = () => {
    // First, so that the file that just ended has no saved position when the playlist moves on.
    forgetResume();
    pl.ended();
  };
  // A file the playlist reached by itself and that can't play is passed over. A memo, not an
  // effect: the player has to stay mounted in the very render where `fallback` appears.
  const skipping = createMemo(() => !!fallback() && stuck() !== props.src && untrack(pl.canSkip));
  createEffect(
    () => (skipping() ? props.src : null),
    (src) => {
      if (src != null && !pl.skip()) setStuck(src);
    },
  );

  useMediaSession({
    prev: pl.prev,
    next: pl.next,
    play: () => void live()?.play()?.catch(() => {}),
    pause: () => live()?.pause(),
    metadata: () => {
      const { name, path } = props.entry;
      const dot = name.lastIndexOf('.');
      return { title: dot > 0 ? name.slice(0, dot) : name, album: path.split('/').slice(-2, -1)[0] ?? '', artwork: [] };
    },
  });

  // ---- fullscreen and picture-in-picture ----
  const toggleFullscreen = () => {
    const v = live();
    if (!v) return;
    if (document.fullscreenElement) {
      void document.exitFullscreen?.()?.catch(() => {});
      return;
    }
    if (wrap?.requestFullscreen) void wrap.requestFullscreen().catch(() => {});
    else (v as HTMLVideoElement & { webkitEnterFullscreen?: () => void }).webkitEnterFullscreen?.();
  };
  const togglePip = () => {
    const v = live();
    if (!v) return;
    if (document.pictureInPictureElement) void document.exitPictureInPicture().catch(() => {});
    else void v.requestPictureInPicture?.()?.catch(() => {});
  };

  const unplayable = () => !!fallback() && !skipping();

  // Built here: the effect phase has no owner to create JSX under.
  const pipIcon = <IconPip />;
  createEffect(unplayable, (fb) => {
    // Once the card shows, nothing that arrives later, such as the metadata, may move on from it.
    if (fb) pl.halt();
    const ok = !fb && document.pictureInPictureEnabled === true && !probe.disablePictureInPicture;
    props.setActions(ok ? [{ id: 'pip', label: 'Picture in picture', icon: pipIcon, run: togglePip }] : []);
  });

  // ---- keys (viewer scope; plain ←/→ stay prev/next in the frame) ----
  useShortcut(
    ' ',
    () => {
      const v = live();
      if (!v) return;
      if (v.paused) void v.play()?.catch(() => {});
      else v.pause();
    },
    { scope: 'viewer' },
  );
  useShortcut('f', toggleFullscreen, { scope: 'viewer' });
  useShortcut(
    'm',
    () => {
      const v = live();
      if (v) v.muted = !v.muted;
    },
    { scope: 'viewer' },
  );
  const seekBy = (d: number) => {
    const v = live();
    if (!v) return;
    const end = Number.isFinite(v.duration) ? v.duration : Infinity;
    v.currentTime = Math.min(end, Math.max(0, v.currentTime + d));
  };
  useShortcut('shift+ArrowLeft', () => seekBy(-SEEK_STEP), { scope: 'viewer' });
  useShortcut('shift+ArrowRight', () => seekBy(SEEK_STEP), { scope: 'viewer' });

  // ---- menus ----
  const [menu, setMenu] = createSignal<'cc' | 'speed' | null>(null, { ownedWrite: true });
  const toggleMenu = (m: 'cc' | 'speed') => setMenu(menu() === m ? null : m);
  const onDoc = (e: Event) => {
    if (menu() && bar && !bar.contains(e.target as Node)) setMenu(null);
  };
  // Capture, so Escape closes the menu without also closing the viewer.
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== 'Escape' || !menu()) return;
    setMenu(null);
    e.preventDefault();
    e.stopPropagation();
  };
  document.addEventListener('pointerdown', onDoc);
  document.addEventListener('keydown', onKey, true);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onDoc);
    document.removeEventListener('keydown', onKey, true);
  });

  const found = () => tracks().map((t) => baseName(t.path)).join(', ');

  return (
    <Show
      when={!unplayable()}
      fallback={<Fallback {...props} reason={fallback()?.reason} detail={fallback()?.detail} />}
    >
      <div class="vvwrap" ref={(el) => (wrap = el)}>
        <video
          ref={(el) => {
            video = el;
            applySpeed();
            el.textTracks?.addEventListener?.('addtrack', onAddTrack);
          }}
          class="vvid"
          data-viewer="video"
          controls
          playsinline
          preload="metadata"
          src={props.src}
          onError={onError}
          onLoadedMetadata={onLoadedMetadata}
          onTimeUpdate={onTimeUpdate}
          onPause={save}
          onPlaying={onPlaying}
          onEnded={onEnded}
        >
          <For each={tracks()}>
            {(t, i) => (
              <track
                kind="subtitles"
                src={t.src}
                srclang={t.lang ?? undefined}
                label={t.label}
                default={i() === defIdx() ? true : undefined}
              />
            )}
          </For>
        </video>
        <Show when={resumeAt() != null}>
          <div class="vtoast" role="status" data-resume>
            <Icon name="play" />
            Resuming from {formatTime(resumeAt() ?? 0)}
            <button class="btn" onClick={startOver}>
              Start over
            </button>
          </div>
        </Show>
        <div class="vbar" ref={(el) => (bar = el)}>
          <div class="vpl" role="group" aria-label="Playlist">
            <button class="ibtn" aria-label="Previous video" title="Previous video (p)" data-prev onClick={() => pl.prev()}>
              <IconPrev />
            </button>
            <button class="ibtn" aria-label="Next video" title="Next video (n)" data-next onClick={() => pl.next()}>
              <IconNext />
            </button>
            <AutoplayButton />
            <RepeatButton />
            <ShuffleButton />
          </div>
          <div class="pop">
            <button
              class="ibtn"
              aria-label="Subtitles"
              title="Subtitles"
              aria-haspopup="menu"
              aria-expanded={ab(menu() === 'cc')}
              data-menu="cc"
              onClick={() => toggleMenu('cc')}
            >
              <IconCc />
            </button>
            <Show when={menu() === 'cc'}>
              <div class="menu" role="menu" aria-label="Subtitles">
                <div class="mhead">Subtitles</div>
                <button
                  class="mi"
                  role="menuitemradio"
                  aria-checked={ab(sel() < 0)}
                  onClick={() => {
                    setSel(-1);
                    setMenu(null);
                  }}
                >
                  Off
                  <Show when={sel() < 0}>
                    <Icon name="check" class="ck" />
                  </Show>
                </button>
                <For each={tracks()}>
                  {(t, i) => (
                    <button
                      class="mi"
                      role="menuitemradio"
                      aria-checked={ab(sel() === i())}
                      onClick={() => {
                        setSel(i());
                        setMenu(null);
                      }}
                    >
                      {t.label}
                      <Show when={sel() === i()}>
                        <Icon name="check" class="ck" />
                      </Show>
                    </button>
                  )}
                </For>
                <div class="msep" />
                <div class="mhead note">
                  {tracks().length ? `Found next to the video: ${found()}` : 'No subtitle files next to the video'}
                </div>
              </div>
            </Show>
          </div>
          <div class="pop">
            <button
              class="ibtn lblbtn"
              aria-label="Playback speed"
              title="Playback speed"
              aria-haspopup="menu"
              aria-expanded={ab(menu() === 'speed')}
              data-menu="speed"
              onClick={() => toggleMenu('speed')}
            >
              {speedLabel(speed())}
            </button>
            <Show when={menu() === 'speed'}>
              <div class="menu spd" role="menu" aria-label="Speed">
                <div class="mhead">Speed</div>
                <For each={SPEEDS as readonly number[]}>
                  {(s) => (
                    <button
                      class="mi"
                      role="menuitemradio"
                      aria-checked={ab(speed() === s)}
                      onClick={() => {
                        setSpeed(s);
                        setMenu(null);
                      }}
                    >
                      {speedLabel(s)}
                      <Show when={speed() === s}>
                        <Icon name="check" class="ck" />
                      </Show>
                    </button>
                  )}
                </For>
              </div>
            </Show>
          </div>
          <button class="ibtn" aria-label="Fullscreen (f)" title="Fullscreen (f)" onClick={toggleFullscreen}>
            <IconFit />
          </button>
        </div>
      </div>
    </Show>
  );
}
