import { fireEvent as fire, render, screen } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry, MetaResponse, SubtitleTrack } from '../../api/types';
import { useShortcut } from '../../lib/keys';
import type { ViewerAction, ViewerProps } from '../types';
import VideoViewer from '.';
import {
  RESUME_MAX,
  SPEED_KEY,
  defaultTrack,
  hevcFallback,
  loadResume,
  loadSpeed,
  resumeKey,
  saveResume,
} from './state';

const EN: SubtitleTrack = { path: '/d/tram.en.vtt', src: '/d/tram.en.vtt', lang: 'en', label: 'English', format: 'vtt' };
const PT: SubtitleTrack = {
  path: '/d/tram.pt-PT.srt',
  src: '/__serv/vtt?path=/d/tram.pt-PT.srt',
  lang: 'pt-PT',
  label: 'Português (Portugal)',
  format: 'srt',
};
const NOLANG: SubtitleTrack = { path: '/d/tram.vtt', src: '/d/tram.vtt', lang: null, label: 'tram', format: 'vtt' };

function entry(name = 'tram.mp4', over: Partial<Entry> = {}): Entry {
  return {
    name,
    path: '/d/' + name,
    kind: 'video',
    mime: name.endsWith('.mkv') ? 'video/x-matroska' : 'video/mp4',
    size: 212_000_000,
    mtime: 1_700_000_000_000,
    isDir: false,
    isSymlink: false,
    hidden: false,
    ...over,
  };
}

function props(e: Entry = entry(), over: Partial<ViewerProps> = {}): ViewerProps {
  return { entry: e, src: e.path, siblings: [e], onEnded() {}, setActions() {}, ...over };
}

function stubApi(opts: { tracks?: SubtitleTrack[]; meta?: MetaResponse } = {}) {
  const fetchMock = vi.fn(async (url: string) => {
    if (url.startsWith('/__serv/api/subtitles')) return Response.json({ tracks: opts.tracks ?? [] });
    if (url.startsWith('/__serv/api/meta')) return Response.json(opts.meta ?? {});
    return new Response('nope', { status: 404 });
  });
  vi.stubGlobal('fetch', fetchMock);
  return fetchMock;
}

async function settle() {
  for (let i = 0; i < 3; i++) {
    await new Promise((r) => setTimeout(r, 0));
    flush();
  }
}

// Solid 2 batches updates; flush so the DOM reflects each event.
function fireEvent(el: Element, e: Event) {
  fire(el, e);
  flush();
}
function click(el: Element) {
  fire.click(el);
  flush();
}

const vid = (c: HTMLElement) => c.querySelector('video') as HTMLVideoElement;
function key(k: string, init: KeyboardEventInit = {}) {
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...init }));
  flush();
}

beforeEach(() => {
  localStorage.clear();
  vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('maybe');
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

// ---- subtitles ----

describe('subtitles', () => {
  it('picks the exact tag, then the primary subtag, else none', () => {
    expect(defaultTrack([EN, PT], 'pt-PT')).toBe(1);
    expect(defaultTrack([EN, PT], 'en-US')).toBe(0);
    expect(defaultTrack([PT, NOLANG], 'pt-BR')).toBe(0);
    expect(defaultTrack([EN, PT, NOLANG], 'fr')).toBe(-1);
    expect(defaultTrack([NOLANG], 'en')).toBe(-1);
    expect(defaultTrack([EN], undefined)).toBe(-1);
  });

  it('adds a track element per sidecar and marks the browser language default', async () => {
    vi.spyOn(navigator, 'language', 'get').mockReturnValue('pt-PT');
    const fetchMock = stubApi({ tracks: [EN, PT, NOLANG] });
    const { container } = render(() => <VideoViewer {...props()} />);
    await settle();
    expect(fetchMock).toHaveBeenCalledWith('/__serv/api/subtitles?path=/d/tram.mp4', expect.anything());
    const els = [...container.querySelectorAll('video > track')] as HTMLTrackElement[];
    expect(els).toHaveLength(3);
    expect(els.map((t) => t.getAttribute('kind'))).toEqual(['subtitles', 'subtitles', 'subtitles']);
    expect(els.map((t) => t.getAttribute('src'))).toEqual([EN.src, PT.src, NOLANG.src]);
    expect(els.map((t) => t.getAttribute('srclang'))).toEqual(['en', 'pt-PT', null]);
    expect(els.map((t) => t.getAttribute('label'))).toEqual(['English', 'Português (Portugal)', 'tram']);
    expect(els.map((t) => t.hasAttribute('default'))).toEqual([false, true, false]);
  });

  it('has no default when no lang matches, and the menu lists the tracks plus Off', async () => {
    vi.spyOn(navigator, 'language', 'get').mockReturnValue('fr-FR');
    stubApi({ tracks: [EN, PT] });
    const { container } = render(() => <VideoViewer {...props()} />);
    await settle();
    expect(container.querySelector('track[default]')).toBeNull();
    click(screen.getByRole('button', { name: 'Subtitles' }));
    const items = screen.getAllByRole('menuitemradio');
    expect(items.map((b) => b.textContent)).toEqual(['Off', 'English', 'Português (Portugal)']);
    expect(items[0]).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByText(/Found next to the video: tram\.en\.vtt, tram\.pt-PT\.srt/)).toBeInTheDocument();
    click(items[1]);
    click(screen.getByRole('button', { name: 'Subtitles' }));
    expect(screen.getByRole('menuitemradio', { name: 'English' })).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByRole('menuitemradio', { name: 'Off' })).toHaveAttribute('aria-checked', 'false');
  });

  it('asks for no sidecars or metadata for a zip entry', async () => {
    const fetchMock = stubApi();
    const e = entry('in.mp4', { path: 'clips/in.mp4' });
    render(() => <VideoViewer {...props(e, { src: '/__serv/zip/entry?path=/a.zip&entry=clips%2Fin.mp4' })} />);
    await settle();
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

// ---- speed ----

describe('speed', () => {
  it('ignores a bad stored value', () => {
    localStorage.setItem(SPEED_KEY, '3');
    expect(loadSpeed()).toBe(1);
  });

  it('offers 0.5× to 2×, applies the pick and persists it in serv:speed', async () => {
    stubApi();
    const first = render(() => <VideoViewer {...props()} />);
    click(screen.getByRole('button', { name: 'Playback speed' }));
    expect(screen.getAllByRole('menuitemradio').map((b) => b.textContent)).toEqual([
      '0.5×',
      '0.75×',
      '1×',
      '1.25×',
      '1.5×',
      '2×',
    ]);
    click(screen.getByRole('menuitemradio', { name: '1.5×' }));
    expect(localStorage.getItem(SPEED_KEY)).toBe('1.5');
    expect(vid(first.container).playbackRate).toBe(1.5);
    expect(screen.getByRole('button', { name: 'Playback speed' })).toHaveTextContent('1.5×');
    first.unmount();

    const again = render(() => <VideoViewer {...props()} />);
    const v = vid(again.container);
    expect(v.playbackRate).toBe(1.5);
    expect(v.defaultPlaybackRate).toBe(1.5);
    expect(screen.getByRole('button', { name: 'Playback speed' })).toHaveTextContent('1.5×');
  });

  it('closes its menu on Escape without the key reaching viewer shortcuts', () => {
    stubApi();
    const close = vi.fn();
    render(() => {
      useShortcut('Escape', close, { scope: 'viewer' });
      return <VideoViewer {...props()} />;
    });
    click(screen.getByRole('button', { name: 'Playback speed' }));
    key('Escape');
    expect(screen.queryByRole('menu')).toBeNull();
    expect(close).not.toHaveBeenCalled();
  });
});

// ---- resume ----

describe('resume', () => {
  const e = entry();
  const k = resumeKey(e);

  it('keys on path, size and mtime', () => {
    expect(k).toBe('serv:resume:/d/tram.mp4:212000000:1700000000000');
  });

  it('seeks to a saved position over 10 s and offers Start over', async () => {
    stubApi();
    saveResume(k, 38, 102);
    const { container } = render(() => <VideoViewer {...props(e)} />);
    const v = vid(container);
    fireEvent(v, new Event('loadedmetadata'));
    expect(v.currentTime).toBe(38);
    const toast = screen.getByRole('status');
    expect(toast).toHaveTextContent('Resuming from 0:38');
    click(screen.getByRole('button', { name: 'Start over' }));
    expect(v.currentTime).toBe(0);
    expect(loadResume(k)).toBeNull();
    expect(screen.queryByText(/Resuming from/)).toBeNull();
  });

  it('starts from the beginning at 10 s or less', () => {
    stubApi();
    saveResume(k, 10, 102);
    const { container } = render(() => <VideoViewer {...props(e)} />);
    const v = vid(container);
    fireEvent(v, new Event('loadedmetadata'));
    expect(v.currentTime).toBe(0);
    expect(screen.queryByText(/Resuming from/)).toBeNull();
  });

  it('saves on pause and every 5 s while playing', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'setTimeout', 'clearTimeout'] });
    stubApi();
    const { container } = render(() => <VideoViewer {...props(e)} />);
    const v = vid(container);
    v.currentTime = 42;
    fireEvent(v, new Event('pause'));
    expect(loadResume(k)).toBe(42);

    vi.spyOn(v, 'paused', 'get').mockReturnValue(false);
    v.currentTime = 50;
    vi.advanceTimersByTime(4999);
    expect(loadResume(k)).toBe(42);
    vi.advanceTimersByTime(1);
    expect(loadResume(k)).toBe(50);
  });

  it('does not overwrite a saved position before it is applied, and clears at 10 s or less', () => {
    stubApi();
    saveResume(k, 38, 102);
    const { container } = render(() => <VideoViewer {...props(e)} />);
    const v = vid(container);
    fireEvent(v, new Event('pause'));
    window.dispatchEvent(new Event('pagehide'));
    expect(loadResume(k)).toBe(38);
    fireEvent(v, new Event('loadedmetadata'));
    v.currentTime = 4;
    fireEvent(v, new Event('pause'));
    expect(loadResume(k)).toBeNull();
  });

  it('resumes the next file when the viewer steps from one video to another', () => {
    stubApi();
    const b = entry('bus.mp4');
    const kb = resumeKey(b);
    saveResume(kb, 120, 300);
    const [cur, setCur] = createSignal(e);
    const { container } = render(() => <VideoViewer {...props(cur())} entry={cur()} src={cur().path} />);
    const v = vid(container);
    fireEvent(v, new Event('loadedmetadata'));
    setCur(b);
    flush();
    expect(vid(container)).toBe(v);
    fireEvent(v, new Event('loadedmetadata'));
    expect(v.currentTime).toBe(120);
    expect(screen.getByRole('status')).toHaveTextContent('Resuming from 2:00');
    fireEvent(v, new Event('pause'));
    expect(loadResume(kb)).toBe(120);
  });

  it('clears the entry past 95% and on ended', () => {
    stubApi();
    const { container } = render(() => <VideoViewer {...props(e)} />);
    const v = vid(container);
    vi.spyOn(v, 'duration', 'get').mockReturnValue(100);
    v.currentTime = 40;
    fireEvent(v, new Event('pause'));
    expect(loadResume(k)).toBe(40);
    v.currentTime = 96;
    fireEvent(v, new Event('pause'));
    expect(loadResume(k)).toBeNull();

    saveResume(k, 40, 100);
    fireEvent(v, new Event('ended'));
    expect(loadResume(k)).toBeNull();
  });

  it('keeps at most 200 entries, evicting the oldest', () => {
    for (let i = 0; i < RESUME_MAX + 5; i++) saveResume(`serv:resume:/v${i}.mp4:1:1`, 30, 100);
    localStorage.setItem('other', 'x');
    const keys = Object.keys(localStorage).filter((x) => x.startsWith('serv:resume:'));
    expect(keys).toHaveLength(RESUME_MAX);
    for (let i = 0; i < 5; i++) expect(loadResume(`serv:resume:/v${i}.mp4:1:1`)).toBeNull();
    expect(loadResume('serv:resume:/v5.mp4:1:1')).toBe(30);
    expect(loadResume(`serv:resume:/v${RESUME_MAX + 4}.mp4:1:1`)).toBe(30);
    expect(localStorage.getItem('other')).toBe('x');
  });

  it('re-saving refreshes an entry so it is not the next evicted', () => {
    for (let i = 0; i < RESUME_MAX; i++) saveResume(`serv:resume:/v${i}.mp4:1:1`, 30, 100);
    saveResume('serv:resume:/v0.mp4:1:1', 31, 100);
    saveResume('serv:resume:/new.mp4:1:1', 30, 100);
    expect(loadResume('serv:resume:/v0.mp4:1:1')).toBe(31);
    expect(loadResume('serv:resume:/v1.mp4:1:1')).toBeNull();
  });
});

// ---- keys ----

describe('keys', () => {
  it('Space, m and Shift+arrows control the video while plain arrows stay prev/next', () => {
    stubApi();
    const prev = vi.fn();
    const next = vi.fn();
    const play = vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue(undefined);
    const pause = vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {});
    const { container } = render(() => {
      // What the frame registers.
      useShortcut('ArrowLeft', prev, { scope: 'viewer' });
      useShortcut('ArrowRight', next, { scope: 'viewer' });
      return <VideoViewer {...props()} />;
    });
    const v = vid(container);
    vi.spyOn(v, 'duration', 'get').mockReturnValue(100);
    v.currentTime = 20;

    key('ArrowRight', { shiftKey: true });
    expect(v.currentTime).toBe(25);
    key('ArrowLeft', { shiftKey: true });
    key('ArrowLeft', { shiftKey: true });
    expect(v.currentTime).toBe(15);
    expect(prev).not.toHaveBeenCalled();
    expect(next).not.toHaveBeenCalled();

    key('ArrowRight');
    key('ArrowLeft');
    expect(next).toHaveBeenCalledTimes(1);
    expect(prev).toHaveBeenCalledTimes(1);
    expect(v.currentTime).toBe(15);

    key(' ');
    expect(play).toHaveBeenCalledTimes(1);
    vi.spyOn(v, 'paused', 'get').mockReturnValue(false);
    key(' ');
    expect(pause).toHaveBeenCalledTimes(1);

    key('m');
    expect(v.muted).toBe(true);
    key('m');
    expect(v.muted).toBe(false);
  });

  it('clamps Shift+arrow seeks to the start and the duration', () => {
    stubApi();
    const { container } = render(() => <VideoViewer {...props()} />);
    const v = vid(container);
    vi.spyOn(v, 'duration', 'get').mockReturnValue(30);
    v.currentTime = 2;
    key('ArrowLeft', { shiftKey: true });
    expect(v.currentTime).toBe(0);
    v.currentTime = 28;
    key('ArrowRight', { shiftKey: true });
    expect(v.currentTime).toBe(30);
  });

  it('f toggles fullscreen on the player', () => {
    stubApi();
    const req = vi.fn().mockResolvedValue(undefined);
    const exit = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(HTMLElement.prototype, 'requestFullscreen', { value: req, configurable: true });
    Object.defineProperty(document, 'exitFullscreen', { value: exit, configurable: true });
    const { container } = render(() => <VideoViewer {...props()} />);
    key('f');
    expect(req).toHaveBeenCalledTimes(1);
    expect(req.mock.contexts[0]).toBe(container.querySelector('.vvwrap'));
    Object.defineProperty(document, 'fullscreenElement', {
      get: () => container.querySelector('.vvwrap'),
      configurable: true,
    });
    key('f');
    expect(exit).toHaveBeenCalledTimes(1);
    delete (document as { fullscreenElement?: unknown }).fullscreenElement;
    delete (HTMLElement.prototype as { requestFullscreen?: unknown }).requestFullscreen;
    delete (document as { exitFullscreen?: unknown }).exitFullscreen;
  });

  it('adds a picture-in-picture action only where the browser supports it', () => {
    stubApi();
    let acts: ViewerAction[] = [];
    const setActions = (a: ViewerAction[]) => (acts = a);
    const r1 = render(() => <VideoViewer {...props(entry(), { setActions })} />);
    expect(acts).toEqual([]);
    r1.unmount();

    Object.defineProperty(document, 'pictureInPictureEnabled', { value: true, configurable: true });
    const pip = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(HTMLVideoElement.prototype, 'requestPictureInPicture', { value: pip, configurable: true });
    render(() => <VideoViewer {...props(entry(), { setActions })} />);
    expect(acts.map((a) => a.id)).toEqual(['pip']);
    acts[0].run();
    expect(pip).toHaveBeenCalledTimes(1);
    delete (document as { pictureInPictureEnabled?: unknown }).pictureInPictureEnabled;
    delete (HTMLVideoElement.prototype as { requestPictureInPicture?: unknown }).requestPictureInPicture;
  });
});

// ---- codec fallback ----

describe('codec fallback', () => {
  const hevc: MetaResponse = { video: { codec: 'hevc', width: 1920, height: 1080, durationMs: 102_000 } };

  it('decides HEVC fallback from the codec and canPlayType', () => {
    const no = () => '';
    const yes = () => 'probably';
    expect(hevcFallback(hevc, no)).toMatch(/HEVC/);
    expect(hevcFallback({ video: { ...hevc.video!, codec: 'H265' } }, no)).toMatch(/HEVC/);
    expect(hevcFallback(hevc, yes)).toBeNull();
    expect(hevcFallback({ video: { ...hevc.video!, codec: 'h264' } }, no)).toBeNull();
    expect(hevcFallback({}, no)).toBeNull();
    expect(hevcFallback(null, no)).toBeNull();
    const probe = vi.fn(() => '');
    hevcFallback(hevc, probe);
    expect(probe).toHaveBeenCalledWith('video/mp4; codecs="hvc1.1.6.L93.B0"');
    for (const [t] of probe.mock.calls as unknown as [string][]) expect(t).toMatch(/codecs="(hvc1|hev1)\.[^"]+"/);
  });

  it('plays HEVC when only a full codec string is supported, as in Chrome', () => {
    // Chrome answers '' for bare "hvc1" but 'probably' for "hvc1.1.6.L93.B0".
    const chrome = (t: string) => (t.includes('codecs="hvc1"') ? '' : t.includes('hvc1.1.6.L93.B0') ? 'probably' : '');
    expect(hevcFallback(hevc, chrome)).toBeNull();
    const main10Only = (t: string) => (t.includes('.2.4.') ? 'maybe' : '');
    expect(hevcFallback(hevc, main10Only)).toBeNull();
  });

  it('shows the fallback with the reason and Download for HEVC the browser lacks', async () => {
    vi.mocked(HTMLMediaElement.prototype.canPlayType).mockImplementation((t) => (/hvc1|hev1/.test(t) ? '' : 'maybe'));
    stubApi({ meta: hevc });
    const { container } = render(() => <VideoViewer {...props()} />);
    expect(vid(container)).not.toBeNull();
    await settle();
    expect(container.querySelector('video')).toBeNull();
    expect(screen.getByRole('heading')).toHaveTextContent("This browser can't play HEVC (H.265) video");
    expect(screen.getByText(/^Download/)).toHaveAttribute('download', 'tram.mp4');
  });

  it('keeps playing HEVC when the browser supports hvc1', async () => {
    stubApi({ meta: hevc });
    const { container } = render(() => <VideoViewer {...props()} />);
    await settle();
    expect(container.querySelector('video')).not.toBeNull();
  });

  it('tries MKV even when canPlayType is empty, and falls back with the reason on error', async () => {
    vi.mocked(HTMLMediaElement.prototype.canPlayType).mockReturnValue('');
    stubApi({ meta: { video: { codec: 'vp9', width: 1, height: 1, durationMs: 1 } } });
    const { container } = render(() => <VideoViewer {...props(entry('clip.mkv'))} />);
    await settle();
    const v = vid(container);
    expect(v).not.toBeNull();
    fireEvent(v, new Event('error'));
    expect(container.querySelector('video')).toBeNull();
    expect(screen.getByRole('heading')).toHaveTextContent("This browser can't play MKV (video/x-matroska)");
    expect(screen.getByText(/vp9 video/)).toBeInTheDocument();
    expect(screen.getByText(/^Download/)).toBeInTheDocument();
  });
});
