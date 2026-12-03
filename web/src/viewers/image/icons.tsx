// Image tool icons from docs/design/mockups/viewers.html that lib/icons.tsx doesn't have.
import type { JSX } from '@solidjs/web';

function Stroke(props: { children: JSX.Element }) {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2">
        {props.children}
      </g>
    </svg>
  );
}

export const IconZoomOut = () => (
  <Stroke>
    <circle cx="11" cy="11" r="8" />
    <path d="m21 21l-4.35-4.35M8 11h6" />
  </Stroke>
);

export const IconZoomIn = () => (
  <Stroke>
    <circle cx="11" cy="11" r="8" />
    <path d="m21 21l-4.35-4.35M11 8v6m-3-3h6" />
  </Stroke>
);

export const IconFit = () => (
  <Stroke>
    <path d="M3 7V5a2 2 0 0 1 2-2h2m10 0h2a2 2 0 0 1 2 2v2m0 10v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2" />
  </Stroke>
);

export const IconRotate = () => (
  <Stroke>
    <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" />
    <path d="M21 3v5h-5" />
  </Stroke>
);

export const IconInfo = () => (
  <Stroke>
    <circle cx="12" cy="12" r="10" />
    <path d="M12 16v-4m0-4h.01" />
  </Stroke>
);

export const IconSlides = () => (
  <Stroke>
    <path d="M2 3h20m-1 0v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V3m4 18l5-5l5 5" />
  </Stroke>
);

export const IconPause = () => (
  <Stroke>
    <rect width="5" height="18" x="14" y="3" rx="1" />
    <rect width="5" height="18" x="5" y="3" rx="1" />
  </Stroke>
);
