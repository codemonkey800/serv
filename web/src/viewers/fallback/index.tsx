import { Show } from '@solidjs/web';
import { kindLabel } from '../../browser/order';
import { formatRelativeTime, formatSize } from '../../lib/format';
import { Icon, KindIcon } from '../../lib/icons';
import type { ViewerProps } from '../types';

/**
 * Shown for kinds without a viewer and for files the browser can't decode. `reason` is the
 * headline; without one the file's name is, with a generic note below.
 */
export default function Fallback(props: ViewerProps & { reason?: string; detail?: string }) {
  const folder = () => props.entry.path.slice(0, props.entry.path.lastIndexOf('/')) || '/';
  const detail = () =>
    props.detail ??
    (props.reason
      ? undefined
      : props.entry.isDir
        ? 'This is a folder.'
        : 'There is no preview for this type of file.');
  return (
    <div class="unsup" data-viewer="fallback">
      <div class="ucard">
        <KindIcon kind={props.entry.kind} class="xl big" />
        <h2>{props.reason ?? props.entry.name}</h2>
        <Show when={detail()}>
          <p>{detail()}</p>
        </Show>
        <Show when={!props.entry.isDir}>
          <div class="btns">
            <a class="btn pri" href={props.src} download={props.entry.name}>
              <Icon name="download" />
              {props.entry.size > 0 ? `Download · ${formatSize(props.entry.size)}` : 'Download'}
            </a>
            <a class="btn" href={props.src} target="_blank" rel="noopener">
              Open raw
            </a>
          </div>
          <dl>
            <dt>Type</dt>
            <dd>{kindLabel(props.entry)}</dd>
            <Show when={props.entry.mtime > 0}>
              <dt>Modified</dt>
              <dd>{formatRelativeTime(props.entry.mtime)}</dd>
            </Show>
            <dt>Path</dt>
            <dd>{folder()}</dd>
          </dl>
        </Show>
      </div>
    </div>
  );
}
