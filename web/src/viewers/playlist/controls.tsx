/** The playlist buttons both media viewers put in their controls. */
import { Show } from '@solidjs/web';
import { IconAutoplay, IconRepeat, IconRepeatOne, IconShuffle } from './icons';
import type { Repeat } from './order';
import { cycleRepeat, repeat, setShuffle, setVideoAutoplay, shuffle, videoAutoplay } from './settings';
import './playlist.css';

/** The repeat setting in words: the button's name, and the toast for the `r` key. */
export const REPEAT_LABEL: Record<Repeat, string> = { off: 'Repeat off', all: 'Repeat all', one: 'Repeat one' };

const ab = (b: boolean) => (b ? 'true' : 'false');

/** One button for the three states: off, all, one. */
export function RepeatButton() {
  return (
    <button
      class="ibtn"
      // Off is not in the name: `aria-pressed` says it.
      aria-label={repeat() === 'off' ? 'Repeat' : REPEAT_LABEL[repeat()]}
      title={`Repeat: ${repeat()} (r)`}
      aria-pressed={ab(repeat() !== 'off')}
      data-repeat={repeat()}
      onClick={() => cycleRepeat()}
    >
      <Show when={repeat() === 'one'} fallback={<IconRepeat />}>
        <IconRepeatOne />
      </Show>
    </button>
  );
}

export function ShuffleButton() {
  return (
    <button
      class="ibtn"
      aria-label="Shuffle"
      title="Shuffle (s)"
      aria-pressed={ab(shuffle())}
      data-shuffle
      onClick={() => setShuffle(!shuffle())}
    >
      <IconShuffle />
    </button>
  );
}

/** Video only: audio always plays the next track. */
export function AutoplayButton() {
  return (
    <button
      class="ibtn"
      aria-label="Autoplay next video"
      title="Autoplay next video"
      aria-pressed={ab(videoAutoplay())}
      data-autoplay
      onClick={() => setVideoAutoplay(!videoAutoplay())}
    >
      <IconAutoplay />
    </button>
  );
}
