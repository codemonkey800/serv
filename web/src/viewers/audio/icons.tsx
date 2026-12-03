// Audio player icons from docs/design/mockups/viewers.html that lib/icons.tsx doesn't have.

const stroke = {
  fill: 'none',
  stroke: 'currentColor',
  'stroke-linecap': 'round',
  'stroke-linejoin': 'round',
  'stroke-width': '2',
} as const;

export function IconPrev() {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <path {...stroke} d="M17.971 4.285A2 2 0 0 1 21 6v12a2 2 0 0 1-3.029 1.715l-9.997-5.998a2 2 0 0 1-.003-3.432zM3 20V4" />
    </svg>
  );
}

export function IconNext() {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <path {...stroke} d="M21 4v16M6.029 4.285A2 2 0 0 0 3 6v12a2 2 0 0 0 3.029 1.715l9.997-5.998a2 2 0 0 0 .003-3.432z" />
    </svg>
  );
}

export function IconPause() {
  return (
    <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
      <g {...stroke}>
        <rect width="5" height="18" x="14" y="3" rx="1" />
        <rect width="5" height="18" x="5" y="3" rx="1" />
      </g>
    </svg>
  );
}
