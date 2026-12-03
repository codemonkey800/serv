import { createEffect } from 'solid-js';
import type { ViewerProps } from '../types';

/**
 * Basic HTML viewer: the page in a sandboxed frame. `allow-scripts` without `allow-same-origin`
 * keeps it off serv's origin, so it can't call the API or read cookies.
 */
export default function HtmlViewer(props: ViewerProps) {
  createEffect(
    () => props.src,
    (src) => {
      props.setActions([
        {
          id: 'open-page',
          label: 'Open page',
          run: () => window.open(src, '_blank', 'noopener'),
        },
      ]);
    },
  );
  return (
    <iframe class="vfrm" data-viewer="html" sandbox="allow-scripts" src={props.src} title={props.entry.name} />
  );
}
