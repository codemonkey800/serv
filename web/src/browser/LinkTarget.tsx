import { Show } from '@solidjs/web';
import type { Entry } from '../api/types';
import { Icon } from '../lib/icons';

/** Link mark for a symlink: an icon, then the root-relative target when the server sent one. */
export function LinkTarget(props: { entry: Entry }) {
  return (
    <Show when={props.entry.isSymlink}>
      <span class="lt" title={title(props.entry)}>
        <span role="img" aria-label="Symbolic link">
          <Icon name="link" />
        </span>
        <Show when={props.entry.linkTarget}>{(t) => <span class="lt-t">{t()}</span>}</Show>
      </span>
    </Show>
  );
}

const title = (e: Entry) => (e.linkTarget ? `Link to ${e.linkTarget}` : 'Symbolic link');
