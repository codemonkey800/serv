// The Upload button, in the header bar and as the mobile FAB. With a mouse it opens the file picker
// straight away. On a touch device it opens a small menu: Choose files, or take a photo or video.
import { Show } from '@solidjs/web';
import { createSignal, onCleanup, onSettled } from 'solid-js';
import { Icon, type IconName } from '../lib/icons';

/** True when the primary pointer is a finger: phones and tablets, not a laptop with a touch screen. */
export const isTouch = () => typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;

type Choice = 'files' | 'camera';

// One line per way to add something. Issue #19 (pastebin) adds its entry here.
const ENTRIES: { id: Choice; label: string; icon: IconName }[] = [
  { id: 'files', label: 'Choose files', icon: 'upload' },
  { id: 'camera', label: 'Take photo or video', icon: 'camera' },
];

export function UploadButton(props: { variant: 'bar' | 'fab'; onFiles: () => void; onCamera: () => void }) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  // Read when pressed, so it is always current and needs no change listener. The same value tells
  // the trigger whether to announce a menu.
  const [touch, setTouch] = createSignal(isTouch(), { ownedWrite: true });
  let root: HTMLElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  let menu: HTMLDivElement | undefined;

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
    else props.onCamera();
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
  onSettled(() => {
    if (open()) menu?.querySelector<HTMLElement>('.mi')?.focus();
  });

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
      <div class="menu upmenu" role="menu" aria-label="Upload" ref={(el: HTMLDivElement) => (menu = el)}>
        {ENTRIES.map((e) => (
          <button class="mi" role="menuitem" onClick={() => choose(e.id)}>
            <Icon name={e.icon} />
            {e.label}
          </button>
        ))}
      </div>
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
