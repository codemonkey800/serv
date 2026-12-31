import { Show } from '@solidjs/web';
import { encodePath } from '../api/client';
import type { ApiError } from '../api/error';
import { currentInfo } from '../api/info';
import { signInHref } from '../api/signin';
import { browseUrl } from '../app/router';
import { Icon, KindIcon } from '../lib/icons';

const parentOf = (d: string): string | null => {
  if (d === '/') return null;
  const t = d.endsWith('/') ? d.slice(0, -1) : d;
  return t.slice(0, t.lastIndexOf('/') + 1) || '/';
};

/** The nearest folder above `d`, labelled for a button. */
function ParentLink(props: { dir: string; label: string; primary?: boolean; back?: boolean }) {
  const p = () => parentOf(props.dir);
  return (
    <Show when={p()}>
      {(to) => (
        <a class={'btn' + (props.primary ? ' pri' : '')} href={browseUrl(to())}>
          <Show when={props.back}>
            <Icon name="chl" />
          </Show>
          {props.label} {to()}
        </a>
      )}
    </Show>
  );
}

export function Loading() {
  return (
    <div class="state loading" role="status" aria-busy="true" data-state="loading">
      <div class="skel-list" aria-hidden="true">
        <span class="skel" />
        <span class="skel" />
        <span class="skel" />
      </div>
      <p>Loading…</p>
    </div>
  );
}

export function Empty(props: { dir: string; hiddenOff: boolean; onShowHidden: () => void }) {
  // The top level of several served folders has no hidden entries, and nothing can be added to it.
  const top = () => props.dir === '/' && currentInfo()?.multiRoot === true;
  return (
    <div class="state" data-state="empty">
      <KindIcon kind="directory" class="art" />
      <h2>{top() ? 'No folders to show' : 'This folder is empty'}</h2>
      <p>{top() ? 'None of the served folders is available to you.' : 'New files show up here when you reload.'}</p>
      <Show when={props.hiddenOff && !top()}>
        <div class="row-btns">
          <button class="btn" onClick={props.onShowHidden}>
            <Icon name="eye" />
            Show hidden files
          </button>
        </div>
      </Show>
    </div>
  );
}

export function NotFound(props: { dir: string }) {
  return (
    <div class="state" data-state="not-found">
      <div class="artbox">
        <Icon name="folderx" />
      </div>
      <h2>
        Nothing here <span class="code bad">404</span>
      </h2>
      <p>
        <span class="path">{props.dir}</span> doesn't exist. It may have been renamed, moved, or deleted.
      </p>
      <div class="row-btns">
        <ParentLink dir={props.dir} label="Go to" primary />
      </div>
    </div>
  );
}

export function Forbidden(props: { dir: string }) {
  // With sign-in on, a 403 is serv's own rules; without, it is the host's file permissions.
  const rules = () => currentInfo()?.auth === true;
  return (
    <div class="state" data-state="forbidden">
      <div class="artbox bad">
        <Icon name="lock" />
      </div>
      <h2>
        Can't open this folder <span class="code bad">403</span>
      </h2>
      <Show
        when={rules()}
        fallback={
          <p>
            serv isn't allowed to read <span class="path">{props.dir}</span>. Change the folder's permissions on
            the host{currentInfo()?.multiRoot ? '.' : ', or start serv with a different root.'}
          </p>
        }
      >
        <p>
          You don't have access to <span class="path">{props.dir}</span>.
          <Show when={currentInfo()?.user}>
            {(name) => (
              <>
                {' '}
                Signed in as <span class="path">{name()}</span>.
              </>
            )}
          </Show>
        </p>
      </Show>
      <div class="row-btns">
        <ParentLink dir={props.dir} label="Back to" back />
      </div>
    </div>
  );
}

/** A listing that failed with 401: the folder needs a sign-in. Without a sign-in URL it is a plain failure. */
export function Unauthorized(props: { dir: string; error: ApiError; onRetry: () => void }) {
  return (
    <Show when={currentInfo()} fallback={<Loading />}>
      {(i) => (
        <Show when={i().signIn} fallback={<Failed dir={props.dir} error={props.error} onRetry={props.onRetry} />}>
          {(signIn) => (
            <div class="state" data-state="sign-in">
              <div class="artbox">
                <Icon name="lock" />
              </div>
              <h2>Sign in to open this folder</h2>
              <p>
                <span class="path">{props.dir}</span> is private. Sign in to see what is in it.
              </p>
              <div class="row-btns">
                <a class="btn pri" href={signInHref(signIn(), encodePath(props.dir))}>
                  Sign in
                </a>
                <ParentLink dir={props.dir} label="Back to" back />
              </div>
            </div>
          )}
        </Show>
      )}
    </Show>
  );
}

export function Failed(props: { dir: string; error: ApiError; onRetry: () => void }) {
  return (
    <div class="state" data-state="error">
      <div class="artbox bad">
        <Icon name="alert" />
      </div>
      <h2>
        Couldn't load this folder
        <Show when={props.error.status}>
          <span class="code bad">{props.error.status}</span>
        </Show>
      </h2>
      <p>
        <span class="path">{props.dir}</span>: {props.error.message}
      </p>
      <div class="row-btns">
        <button class="btn pri" onClick={props.onRetry}>
          Try again
        </button>
        <ParentLink dir={props.dir} label="Back to" back />
      </div>
    </div>
  );
}
