import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal } from 'solid-js';
import { listings } from '../../api/cache';
import { thumbUrl, zipEntryUrl } from '../../api/client';
import { currentInfo } from '../../api/info';
import type { Entry } from '../../api/types';
import { dir, entry as zipEntryParam, path, rawUrl } from '../../app/router';
import { showHidden } from '../../browser/order';
import { markThumbFailed, thumbFailed } from '../../browser/sizes';
import { Icon, KindIcon } from '../../lib/icons';
import { useShortcut } from '../../lib/keys';
import { createVirtualizer } from '../../lib/virtual';
import { RepeatButton, ShuffleButton } from '../playlist/controls';
import { IconNext, IconPrev } from '../playlist/icons';
import { createPlaylist, useMediaSession } from '../playlist/player';
import type { ViewerProps } from '../types';
import { IconPause } from './icons';
import { findCover, trackTitle } from './playlist';
import './audio.css';

/** Playlist row height, in px. */
const ROW_H = 56;

/** Raw bytes URL of a sibling, inside the archive when the current file is a zip entry. */
function bytesUrl(e: Entry): string {
  return zipEntryParam() != null ? zipEntryUrl(path(), e.path) : rawUrl(e.path);
}

/**
 * Audio player with the folder as its playlist. Ending a track advances to the next audio file,
 * and playback continues there, in folder or shuffled order, as the repeat setting says.
 */
export default function AudioViewer(props: ViewerProps) {
  let audio: HTMLAudioElement | undefined;
  let scrollEl: HTMLDivElement | undefined;

  const [playing, setPlaying] = createSignal(false, { ownedWrite: true });

  const pl = createPlaylist({
    kind: 'audio',
    props,
    media: () => audio,
    advance: () => true,
    onBlocked: () => setPlaying(false),
  });

  // The siblings miss images when the same-type toggle is on, so the cached folder listing is
  // searched too. Archives have only their siblings.
  const cover = createMemo(() => {
    const hit = findCover(props.siblings);
    if (hit || zipEntryParam() != null) return hit;
    const l = listings.get(dir(), showHidden()) ?? listings.get(dir(), true);
    return l ? findCover(l.entries) : null;
  });

  // Without a folder image, the track's embedded art (the server's thumbnail of it) is used. It is
  // loaded off the page first, so the icon stays until there is a picture to show.
  const [embedded, setEmbedded] = createSignal<string | null>(null, { ownedWrite: true });
  // A memo, so that the effect runs only when the URL changes: `thumbFailed` also changes when any
  // other file's thumbnail fails.
  const probeUrl = createMemo(() => {
    // Until the listing is in, a folder image can't be ruled out.
    if (props.pending || cover() || zipEntryParam() != null) return null;
    const i = currentInfo();
    if (!i?.thumbs || !i.ffmpeg) return null;
    const p = props.entry.path;
    const url = thumbUrl(p, 512);
    // This player's failures are recorded under the URL, so they don't take the grid's thumbnail away.
    return thumbFailed(p) || thumbFailed(url) ? null : url;
  });
  createEffect(probeUrl, (url) => {
    setEmbedded(null);
    if (url == null) return;
    const probe = new Image();
    probe.onload = () => setEmbedded(url);
    probe.onerror = () => markThumbFailed(url);
    probe.src = url;
    // A late answer for a previous track is ignored.
    return () => {
      probe.onload = null;
      probe.onerror = null;
    };
  });
  const coverSrc = () => {
    const c = cover();
    return c ? bytesUrl(c) : embedded();
  };

  const toggle = () => {
    if (!audio) return;
    if (audio.paused) audio.play()?.catch(() => {});
    else audio.pause();
  };

  useShortcut(' ', toggle, { scope: 'viewer' });

  useMediaSession({
    prev: pl.prev,
    next: pl.next,
    play: () => audio?.play()?.catch(() => {}),
    pause: () => audio?.pause(),
    metadata: () => {
      const art = coverSrc();
      const album = dir().replace(/\/$/, '').split('/').pop() || '';
      return { title: trackTitle(props.entry), album, artwork: art ? [{ src: art }] : [] };
    },
  });

  // ---- playlist ----
  const v = createVirtualizer(() => {
    const list = pl.tracks();
    return {
      count: list.length,
      getScrollElement: () => scrollEl ?? null,
      estimateSize: () => ROW_H,
      getItemKey: (i: number) => list[i]?.path ?? i,
      overscan: 8,
      initialRect: { width: 340, height: 720 },
    };
  });
  createEffect(pl.index, (i) => {
    if (i >= 0) v.scrollToIndex(i, { align: 'auto' });
  });

  const onRowClick = (ev: MouseEvent, e: Entry) => {
    if (ev.button !== 0 || ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.altKey) return;
    ev.preventDefault();
    pl.goTo(e);
  };

  const count = () => {
    const n = pl.tracks().length;
    return n === 1 ? '1 track' : `${n} tracks`;
  };

  return (
    <div class="aud" data-viewer="audio">
      <div class="player">
        <div class="art" data-cover={cover() ? cover()!.name : undefined}>
          <Show when={coverSrc()} fallback={<KindIcon kind="audio" class="big" />}>
            {(s) => <img src={s()} alt="" />}
          </Show>
        </div>
        <div class="ttl">
          <b data-title>{trackTitle(props.entry)}</b>
          <small>{props.entry.name}</small>
        </div>
        <audio
          ref={(el) => (audio = el)}
          controls
          preload="metadata"
          src={props.src}
          onPlay={() => setPlaying(true)}
          onPause={() => setPlaying(false)}
          onPlaying={pl.started}
          onEnded={pl.ended}
        />
        <div class="ctrls">
          <ShuffleButton />
          <button class="ibtn" aria-label="Previous track" title="Previous track (p)" data-prev onClick={pl.prev}>
            <IconPrev />
          </button>
          <button class="play" aria-label={playing() ? 'Pause' : 'Play'} title={playing() ? 'Pause (Space)' : 'Play (Space)'} onClick={toggle}>
            <Show when={playing()} fallback={<Icon name="play" />}>
              <IconPause />
            </Show>
          </button>
          <button class="ibtn" aria-label="Next track" title="Next track (n)" data-next onClick={pl.next}>
            <IconNext />
          </button>
          <RepeatButton />
        </div>
      </div>
      <aside class="plist" aria-label="Playlist">
        <h3>
          In this folder<small>{count()}</small>
        </h3>
        <div class="pscroll" ref={(el) => (scrollEl = el)}>
          <div class="ptracks" role="list" style={{ height: `${v.totalSize()}px` }}>
            <For each={v.items()} keyed={(it) => it.key}>
              {(item) => {
                const e = () => pl.tracks()[item().index] as Entry | undefined;
                return (
                  <Show when={e()}>
                    {(t) => {
                      const on = () => t().path === props.entry.path;
                      return (
                        <a
                          class={on() ? 'pi on' : 'pi'}
                          role="listitem"
                          href={pl.trackUrl(t())}
                          data-external
                          data-track={t().path}
                          aria-current={on() ? 'true' : undefined}
                          style={{ top: `${item().start}px` }}
                          onClick={(ev) => onRowClick(ev, t())}
                        >
                          <span class="n">
                            <Show when={on()} fallback={item().index + 1}>
                              <span class="eq" aria-hidden="true">
                                <i />
                                <i />
                                <i />
                              </span>
                            </Show>
                          </span>
                          <KindIcon kind="audio" />
                          <div style={{ 'min-width': '0' }}>
                            <b>{trackTitle(t())}</b>
                            <small>{t().name}</small>
                          </div>
                        </a>
                      );
                    }}
                  </Show>
                );
              }}
            </For>
          </div>
        </div>
      </aside>
    </div>
  );
}
