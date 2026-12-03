// Video-player icons from docs/design/mockups/viewers.html (cc, fit) plus picture-in-picture.

const stroke = {
  fill: 'none',
  stroke: 'currentColor',
  'stroke-linecap': 'round',
  'stroke-linejoin': 'round',
  'stroke-width': '2',
} as const;

export function IconCc() {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <g {...stroke}>
        <rect width="18" height="14" x="3" y="5" rx="2" ry="2" />
        <path d="M7 15h4m4 0h2M7 11h2m4 0h4" />
      </g>
    </svg>
  );
}

export function IconFit() {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <path {...stroke} d="M3 7V5a2 2 0 0 1 2-2h2m10 0h2a2 2 0 0 1 2 2v2m0 10v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2" />
    </svg>
  );
}

export function IconPip() {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <g {...stroke}>
        <path d="M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h4" />
        <rect width="10" height="7" x="12" y="13" rx="2" />
      </g>
    </svg>
  );
}
