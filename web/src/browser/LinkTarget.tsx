import { Show } from '@solidjs/web';
import type { Entry } from '../api/types';
import { Icon } from '../lib/icons';

/** Link mark for a symlink: an icon, then the root-relative target when the server sent one. */
export function LinkTarget(props: { entry: Entry }) {
  return (
    <Show when={props.entry.isSymlink}>
      <span class="lt" title={label(props.entry)}>
        <span role="img" aria-label={label(props.entry)}>
          <Icon name="link" />
        </span>
        <Show when={props.entry.linkTarget}>{(t) => t()}</Show>
      </span>
    </Show>
  );
}

const label = (e: Entry) => (e.linkTarget ? `Link to ${e.linkTarget}` : 'Symbolic link');
