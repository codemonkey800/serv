/** Stepping between audio and video in the real viewer frame, where one viewer replaces the other. */
import { render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ViewerFrame, resetViewer } from '../../viewer';
import { clearPreloads } from '../../viewer/preload';
import { startRouter } from '../../app/router';
import { entry, go, listing, press, resetAll, settle, stubServer } from '../../browser/testutil';
import { resetPlaylist } from './player';

const D = '/d/';
const files = listing(D, [
  entry(D, 'a.mp3', 'audio', { mime: 'audio/mpeg' }),
  entry(D, 'b.mp4', 'video', { mime: 'video/mp4' }),
  entry(D, 'c.mp3', 'audio', { mime: 'audio/mpeg' }),
]);

const handlers = new Map<string, (() => void) | null>();
const session = {
  metadata: null as { init: { title: string } } | null,
  setActionHandler: (action: string, h: (() => void) | null) => void handlers.set(action, h),
};
const ACTIONS = ['previoustrack', 'nexttrack', 'play', 'pause'];

let stopRouter: () => void;
beforeEach(() => {
  resetAll();
  resetViewer();
  resetPlaylist();
  clearPreloads();
  handlers.clear();
  session.metadata = null;
  // On the real navigator: the playlist's virtualizer reads `userAgent`, which a copy can't answer.
  Object.defineProperty(navigator, 'mediaSession', { value: session, configurable: true });
  vi.stubGlobal(
    'MediaMetadata',
    class {
      constructor(public init: { title: string }) {}
    },
  );
  vi.stubGlobal('Image', class {});
  stubServer({ lists: { [D]: files } });
  vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('maybe');
  vi.spyOn(HTMLMediaElement.prototype, 'play').mockImplementation(() => Promise.resolve());
  Object.defineProperty(document, 'pictureInPictureEnabled', { value: true, configurable: true });
  stopRouter = startRouter();
});
afterEach(() => {
  stopRouter();
  delete (document as { pictureInPictureEnabled?: unknown }).pictureInPictureEnabled;
  delete (navigator as { mediaSession?: unknown }).mediaSession;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/** Waits for the lazy viewer of `name` to replace the one before it. */
async function shown(container: HTMLElement, name: string) {
  const kind = name.endsWith('.mp3') ? 'audio' : 'video';
  await vi.waitFor(() => {
    flush();
    // The viewer's own element: the frame preloads the neighbouring files in hidden ones.
    expect(container.querySelector(`.vmain ${kind}`)?.getAttribute('src')).toContain(name);
  });
  await settle();
}

describe('stepping between audio and video', () => {
  it('leaves the OS media controls and the picture-in-picture button with the viewer shown', async () => {
    go(D + 'a.mp3?view');
    const { container } = render(() => <ViewerFrame />);
    await settle();

    const check = async (name: string) => {
      await shown(container, name);
      for (const action of ACTIONS) expect(handlers.get(action), `${action} on ${name}`).toBeTypeOf('function');
      expect(session.metadata?.init.title, `title on ${name}`).toBe(name.slice(0, -4));
      const pip = screen.queryAllByRole('button', { name: 'Picture in picture' });
      expect(pip.length > 0, `picture in picture on ${name}`).toBe(name.endsWith('.mp4'));
    };

    await check('a.mp3');
    // Both directions, twice: the first visit of each kind loads its viewer, later ones don't.
    for (const [arrow, name] of [
      ['ArrowRight', 'b.mp4'],
      ['ArrowRight', 'c.mp3'],
      ['ArrowLeft', 'b.mp4'],
      ['ArrowLeft', 'a.mp3'],
    ]) {
      press(arrow);
      await check(name);
    }

    // The handlers that are left are the shown viewer's own: audio's next goes to the next audio file.
    handlers.get('nexttrack')?.();
    await check('c.mp3');
  });
});
