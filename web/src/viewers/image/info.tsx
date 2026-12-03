import { For, Show, type JSX } from '@solidjs/web';
import type { Entry, MetaResponse } from '../../api/types';
import { formatRelativeTime, formatSize } from '../../lib/format';
import { Icon } from '../../lib/icons';
import type { Size } from './zoom';

export type MetaState =
  | { status: 'loading' }
  | { status: 'ok'; data: MetaResponse }
  | { status: 'error' }
  /** No meta route for this source, such as a zip entry. */
  | { status: 'none' };

/** The EXIF label the server puts coordinates under, as `lat, lon` in signed decimal degrees. */
export const GPS_LABEL = 'GPS';

export interface Gps {
  lat: number;
  lon: number;
}

export function parseGps(value: string): Gps | null {
  const m = /^\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*$/.exec(value);
  if (!m) return null;
  const lat = Number(m[1]);
  const lon = Number(m[2]);
  if (Math.abs(lat) > 90 || Math.abs(lon) > 180) return null;
  return { lat, lon };
}

/** `38.7139° N, 9.1334° W`. */
export function formatGps(g: Gps): string {
  const ns = g.lat < 0 ? 'S' : 'N';
  const ew = g.lon < 0 ? 'W' : 'E';
  return `${Math.abs(g.lat).toFixed(4)}° ${ns}, ${Math.abs(g.lon).toFixed(4)}° ${ew}`;
}

export function osmUrl(g: Gps): string {
  return `https://www.openstreetmap.org/?mlat=${g.lat}&mlon=${g.lon}#map=15/${g.lat}/${g.lon}`;
}

/** `4032 × 3024 · 12.2 MP`. */
export function formatDims(w: number, h: number): string {
  const mp = (w * h) / 1e6;
  return mp >= 0.1 ? `${w} × ${h} · ${mp.toFixed(1)} MP` : `${w} × ${h}`;
}

export function InfoPanel(props: {
  entry: Entry;
  natural: Size | null;
  meta: MetaState | null;
  /** The note's icon, passed in so this module stays a leaf. */
  icon: JSX.Element;
  onClose: () => void;
}) {
  const data = () => (props.meta?.status === 'ok' ? props.meta.data : null);
  const dims = () => {
    const d = data();
    if (d?.width && d.height) return formatDims(d.width, d.height);
    const n = props.natural;
    return n ? formatDims(n.w, n.h) : null;
  };
  const exif = () => Object.entries(data()?.exif ?? {});
  return (
    <aside class="side iside" aria-label="Photo details" data-info>
      <div class="sidehead">
        <h3>Photo details</h3>
        <button class="ibtn" aria-label="Close details" title="Close (i)" onClick={() => props.onClose()}>
          <Icon name="close" />
        </button>
      </div>
      <dl class="kv">
        <For each={exif()}>
          {([label, value]) => {
            const g = label === GPS_LABEL ? parseGps(value) : null;
            return (
              <>
                <dt>{g ? 'Location' : label}</dt>
                {g ? (
                  <dd class="mono">
                    <a href={osmUrl(g)} target="_blank" rel="noopener noreferrer" title="Open in OpenStreetMap">
                      {formatGps(g)}
                    </a>
                  </dd>
                ) : (
                  <dd>{value}</dd>
                )}
              </>
            );
          }}
        </For>
        <Show when={dims()}>
          {(d) => (
            <>
              <dt>Dimensions</dt>
              <dd>{d()}</dd>
            </>
          )}
        </Show>
        <Show when={props.entry.size > 0}>
          <dt>Size</dt>
          <dd>{formatSize(props.entry.size)}</dd>
        </Show>
        <Show when={props.entry.mtime > 0}>
          <dt>Modified</dt>
          <dd>{formatRelativeTime(props.entry.mtime)}</dd>
        </Show>
      </dl>
      <Show when={props.meta?.status === 'loading'}>
        <p class="istat" aria-busy="true">
          Reading photo details…
        </p>
      </Show>
      <Show when={props.meta?.status === 'error'}>
        <p class="istat">Couldn't read this file's details.</p>
      </Show>
      <Show when={props.meta?.status === 'ok' && exif().length === 0}>
        <p class="istat">No EXIF data in this file.</p>
      </Show>
      <div class="note">
        {props.icon}
        Read from the file's EXIF data. serv never uploads it anywhere.
      </div>
    </aside>
  );
}
