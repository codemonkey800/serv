import { Show } from '@solidjs/web';
import type { ApiError } from '../api/error';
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

export function Empty(props: { hiddenOff: boolean; onShowHidden: () => void }) {
  return (
    <div class="state" data-state="empty">
      <KindIcon kind="directory" class="art" />
      <h2>This folder is empty</h2>
      <p>New files show up here when you reload.</p>
      <Show when={props.hiddenOff}>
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
  return (
    <div class="state" data-state="forbidden">
      <div class="artbox bad">
        <Icon name="lock" />
      </div>
      <h2>
        Can't open this folder <span class="code bad">403</span>
      </h2>
      <p>
        serv isn't allowed to read <span class="path">{props.dir}</span>. Change the folder's permissions on
        the host, or start serv with a different root.
      </p>
      <div class="row-btns">
        <ParentLink dir={props.dir} label="Back to" back />
      </div>
    </div>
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
