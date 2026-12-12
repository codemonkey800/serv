// The Upload button, in the header bar and as the mobile FAB. With a mouse it opens the file picker
// straight away. On a touch device it opens a small menu: Choose files, Take photo, Record video, New paste or New file.
import { Show } from '@solidjs/web';
import { createEffect, createSignal, onCleanup, onSettled } from 'solid-js';
import { Icon, type IconName } from '../lib/icons';

/** True when the primary pointer is a finger: phones and tablets, not a laptop with a touch screen. */
export const isTouch = () => typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;

type Choice = 'files' | 'photo' | 'video' | 'paste' | 'newfile';

// What a capture entry asks the camera for. Android Chrome opens the camera directly only when every
// accepted type is an image, or every one is a video, so photo and video are separate entries.
export type CaptureAccept = 'image/*' | 'video/*';

// One line per way to add something.
const ENTRIES: { id: Choice; label: string; icon: IconName }[] = [
  { id: 'files', label: 'Choose files', icon: 'upload' },
  { id: 'photo', label: 'Take photo', icon: 'camera' },
  { id: 'video', label: 'Record video', icon: 'play' },
  { id: 'paste', label: 'New paste', icon: 'paste' },
  { id: 'newfile', label: 'New file', icon: 'fileplus' },
];

export function UploadButton(props: {
  variant: 'bar' | 'fab';
  /** The folder being browsed. The menu closes when it changes. */
  dir: string;
  onFiles: () => void;
  onCamera: (accept: CaptureAccept) => void;
  onPaste: () => void;
  /** Adds a "New file" row to the touch menu. Leave it out when the folder doesn't allow editing. */
  onNewFile?: () => void;
}) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  // Read when pressed, so it is always current and needs no change listener. The same value tells
  // the trigger whether to announce a menu.
  const [touch, setTouch] = createSignal(isTouch(), { ownedWrite: true });
  let root: HTMLElement | undefined;
  let trigger: HTMLButtonElement | undefined;

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  const press = () => {
    const t = isTouch();
    setTouch(t);
    if (t) setOpen(!open());
    else props.onFiles();
  };
  // Closing first, then calling in the same click, keeps the user gesture for the input's click().
  const choose = (id: Choice) => {
    close();
    if (id === 'files') props.onFiles();
    else if (id === 'paste') props.onPaste();
    else if (id === 'newfile') props.onNewFile?.();
    else props.onCamera(id === 'photo' ? 'image/*' : 'video/*');
  };
  const onDocPointer = (e: PointerEvent) => {
    if (open() && root && !root.contains(e.target as Node)) close();
  };
  const onDocKey = (e: KeyboardEvent) => {
    if (open() && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  };
  document.addEventListener('pointerdown', onDocPointer);
  document.addEventListener('keydown', onDocKey, true);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onDocPointer);
    document.removeEventListener('keydown', onDocKey, true);
  });
  // Leaving the folder (browser Back, a link) closes the menu.
  createEffect(
    () => props.dir,
    (d, prev) => {
      if (prev !== undefined && d !== prev) setOpen(false);
    },
  );

  const button = () =>
    props.variant === 'bar' ? (
      <button
        ref={(el: HTMLButtonElement) => (trigger = el)}
        class="btn pri"
        title="Upload files"
        aria-haspopup={touch() ? 'menu' : undefined}
        aria-expanded={touch() ? (open() ? 'true' : 'false') : undefined}
        onClick={press}
      >
        <Icon name="upload" />
        Upload
      </button>
    ) : (
      <button
        ref={(el: HTMLButtonElement) => (trigger = el)}
        class="fab"
        aria-label="Upload"
        aria-haspopup={touch() ? 'menu' : undefined}
        aria-expanded={touch() ? (open() ? 'true' : 'false') : undefined}
        onClick={press}
      >
        <Icon name="upload" />
      </button>
    );

  const list = () => (
    <Show when={open()}>
      <UploadMenu entries={ENTRIES.filter((e) => e.id !== 'newfile' || props.onNewFile)} onChoose={choose} onBlur={close} />
    </Show>
  );

  return props.variant === 'bar' ? (
    <span class="pop hide-sm" ref={(el: HTMLElement) => (root = el)}>
      {button()}
      {list()}
    </span>
  ) : (
    <span class="upfab" ref={(el: HTMLElement) => (root = el)}>
      {button()}
      {list()}
    </span>
  );
}

/** The open menu. A child of the Show, so focusing the first item runs each time it opens. */
function UploadMenu(props: { entries: typeof ENTRIES; onChoose: (id: Choice) => void; onBlur: () => void }) {
  let el: HTMLDivElement | undefined;
  window.addEventListener('blur', props.onBlur);
  onCleanup(() => window.removeEventListener('blur', props.onBlur));
  onSettled(() => el?.querySelector<HTMLElement>('.mi')?.focus());
  return (
    <div class="menu upmenu" role="menu" aria-label="Upload" ref={(x: HTMLDivElement) => (el = x)}>
      {props.entries.map((e) => (
        <button class="mi" role="menuitem" onClick={() => props.onChoose(e.id)}>
          <Icon name={e.icon} />
          {e.label}
        </button>
      ))}
    </div>
  );
}
