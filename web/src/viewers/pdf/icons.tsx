// PDF tool icons that lib/icons.tsx and the image viewer's icons don't have.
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

/** Fit page: a page inside a frame. */
export const IconFitPage = () => (
  <Stroke>
    <rect x="7" y="4" width="10" height="16" rx="1.5" />
    <path d="M3 8V5a2 2 0 0 1 2-2M21 8V5a2 2 0 0 0-2-2M3 16v3a2 2 0 0 0 2 2M21 16v3a2 2 0 0 1-2 2" />
  </Stroke>
);

/** Fit width: arrows to both edges. */
export const IconFitWidth = () => (
  <Stroke>
    <path d="M3 4v16M21 4v16M7 12h10M10 9l-3 3l3 3M14 9l3 3l-3 3" />
  </Stroke>
);

/** Outline sidebar. */
export const IconSidebar = () => (
  <Stroke>
    <rect x="3" y="4" width="18" height="16" rx="2" />
    <path d="M9 4v16M5.5 8h1M5.5 11h1M5.5 14h1" />
  </Stroke>
);

/** Invert pages: a half-filled circle. */
export const IconContrast = () => (
  <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
    <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="2" />
    <path d="M12 3a9 9 0 0 1 0 18z" fill="currentColor" />
  </svg>
);

/** The browser's own viewer: a window. */
export const IconWindow = () => (
  <Stroke>
    <rect x="3" y="4" width="18" height="16" rx="2" />
    <path d="M3 9h18M6.5 6.5h.01M9 6.5h.01" />
  </Stroke>
);
