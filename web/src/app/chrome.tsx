// Header pieces shared by the folder pages' header and the file viewer's.
import { Show } from '@solidjs/web';
import { createSignal } from 'solid-js';
import { currentInfo } from '../api/info';
import { currentNext, signInHref } from '../api/signin';
import { Icon, type IconName } from '../lib/icons';
import { theme } from './theme';

/**
 * The folder pages' header, while it is up. It is removed while a file is viewed and comes back as a
 * new element, so whatever is portalled into it follows this instead of looking it up once.
 */
export const [folderHeader, setFolderHeader] = createSignal<HTMLElement | null>(null, { ownedWrite: true });

const THEME_ICON: Record<string, IconName> = { system: 'monitor', light: 'sun', dark: 'moon' };

/**
 * The header's label: `--title`, else `serv`. Until info loads it is the page's own `<title>`,
 * which the server wrote from the same flag, so the label never changes after load.
 */
export function brandLabel(): string {
  return currentInfo()?.title ?? (document.title || 'serv');
}

export function BrandMark() {
  return (
    <>
      <svg viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">
        <rect width="24" height="24" rx="6" fill="#7c3aed" />
        <path d="M5 16a7 7 0 0 1 14 0z" fill="#fff" />
        <rect x="4" y="16.5" width="16" height="2" rx="1" fill="#fff" />
        <circle cx="12" cy="7.6" r="1.3" fill="#fff" />
      </svg>
      <span title={currentInfo()?.title}>{brandLabel()}</span>
    </>
  );
}

/**
 * "Sign in" for a caller who could sign in, the signed-in name for one who has. Neither when serv
 * has no users. A real navigation: `/__serv` URLs are left to the browser, and `next` follows the
 * route. `item` renders a menu row instead of a header button.
 */
export function Account(props: { item?: boolean }) {
  return (
    <>
      <Show when={currentInfo()?.signIn}>
        {(signIn) => (
          <a class={props.item ? 'mi' : 'btn'} href={signInHref(signIn(), currentNext())} aria-label="Sign in">
            <Icon name="log-in" />
            <span class={props.item ? undefined : 'hide-sm'}>Sign in</span>
          </a>
        )}
      </Show>
      <Show when={currentInfo()?.user}>
        {(user) => (
          <span
            class={props.item ? 'mi who-i' : 'who'}
            title={`Signed in as ${user()}`}
            aria-label={`Signed in as ${user()}`}
          >
            <Icon name="user" />
            <span class={props.item ? 'mi-n' : 'who-n'}>{user()}</span>
          </span>
        )}
      </Show>
    </>
  );
}

/** Cycles the theme. `item` renders a menu row instead of a header button. */
export function ThemeToggle(props: { item?: boolean }) {
  const t = theme();
  return (
    <button
      class={props.item ? 'mi' : 'ibtn'}
      aria-label={`Theme: ${t.mode()}`}
      title={`Theme: ${t.mode()} (click to change)`}
      onClick={t.cycle}
    >
      <Icon name={THEME_ICON[t.mode()]} />
      <Show when={props.item}>
        Theme
        <small>{t.mode()}</small>
      </Show>
    </button>
  );
}
