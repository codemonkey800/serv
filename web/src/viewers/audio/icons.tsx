// The audio player's pause icon, from docs/design/mockups/viewers.html; lib/icons.tsx doesn't have it.

const stroke = {
  fill: 'none',
  stroke: 'currentColor',
  'stroke-linecap': 'round',
  'stroke-linejoin': 'round',
  'stroke-width': '2',
} as const;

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
