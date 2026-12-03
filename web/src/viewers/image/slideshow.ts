import { createSignal } from 'solid-js';

/** Slideshow intervals offered in the toolbar, in seconds. */
export const INTERVALS = [3, 5, 10] as const;

export interface SlideState {
  seconds: number;
  paused: boolean;
  /** Bumped each time a slide's countdown starts over, to restart the progress bar. */
  epoch: number;
}

export interface Slideshow {
  state: () => SlideState | null;
  start: (seconds: number) => void;
  stop: () => void;
  /** Pauses a running slideshow, or resumes a paused one with the time it had left. */
  togglePause: () => void;
  /** Starts the current slide's countdown over, as when a new image shows. */
  restart: () => void;
  isPlaying: () => boolean;
}

/** A timer that calls `onTick` every `seconds` while playing. Reads go through plain state. */
export function createSlideshow(onTick: () => void): Slideshow {
  const [state, setState] = createSignal<SlideState | null>(null, { ownedWrite: true });
  let cur: SlideState | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let startedAt = 0;
  let remaining = 0;

  const publish = (s: SlideState | null) => {
    cur = s;
    setState(s && { ...s });
  };
  const clear = () => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
  };
  const arm = (ms: number) => {
    clear();
    startedAt = Date.now();
    remaining = ms;
    timer = setTimeout(fire, ms);
  };
  const fire = () => {
    timer = undefined;
    if (!cur) return;
    onTick();
    // onTick may have stopped or restarted the show.
    if (cur && !cur.paused && timer === undefined) {
      arm(cur.seconds * 1000);
      publish({ ...cur, epoch: cur.epoch + 1 });
    }
  };

  return {
    state,
    isPlaying: () => cur !== null,
    start(seconds) {
      arm(seconds * 1000);
      publish({ seconds, paused: false, epoch: (cur?.epoch ?? 0) + 1 });
    },
    stop() {
      clear();
      if (cur) publish(null);
    },
    togglePause() {
      if (!cur) return;
      if (cur.paused) {
        arm(remaining);
        publish({ ...cur, paused: false });
      } else {
        clear();
        remaining = Math.max(0, remaining - (Date.now() - startedAt));
        publish({ ...cur, paused: true });
      }
    },
    restart() {
      if (!cur) return;
      if (cur.paused) {
        remaining = cur.seconds * 1000;
        clear();
      } else arm(cur.seconds * 1000);
      publish({ ...cur, epoch: cur.epoch + 1 });
    },
  };
}
