// The upload panel: per-file and total progress, cancel, retry.
import { For, Show } from '@solidjs/web';
import { createMemo, createSignal } from 'solid-js';
import { formatSize } from '../lib/format';
import { Icon, KindIcon } from '../lib/icons';
import { guessKind } from './names';
import type { UploadItem, UploadQueue, UploadStatus } from './uploads';

/** Rows the panel renders at most; the rest are summarised. Active ones come first. */
const MAX_ROWS = 100;
const RANK: Record<UploadStatus, number> = {
  uploading: 0,
  conflict: 1,
  failed: 2,
  waiting: 3,
  done: 4,
  skipped: 5,
  canceled: 6,
};

interface Row {
  id: number;
  name: string;
  kind: ReturnType<typeof guessKind>;
  status: UploadStatus;
  size: number;
  loaded: number;
  base: number;
  error?: string;
  startedAt: number;
  resuming: boolean;
}

const snap = (i: UploadItem): Row => ({
  id: i.id,
  name: i.name,
  kind: guessKind(i.name),
  status: i.status,
  size: i.size,
  loaded: i.loaded,
  base: i.base,
  error: i.error,
  startedAt: i.startedAt,
  resuming: i.resuming,
});

function secondsLeft(r: Row, now: number): string {
  const secs = (now - r.startedAt) / 1000;
  // The rate is of the bytes this start sent, not those the server already held.
  const sent = r.loaded - r.base;
  if (sent <= 0 || secs <= 0) return '';
  const left = Math.ceil((r.size - r.loaded) / (sent / secs));
  return left > 0 ? ` · ${left} s left` : '';
}

export function statusText(r: Row, now = Date.now()): string {
  switch (r.status) {
    case 'uploading':
      if (r.resuming) return `${formatSize(r.loaded)} of ${formatSize(r.size)} · Resuming…`;
      return `${formatSize(r.loaded)} of ${formatSize(r.size)}${secondsLeft(r, now)}`;
    case 'done':
      return `${formatSize(r.size)} · Done`;
    case 'failed':
      return `${formatSize(r.size)} · Failed: ${r.error ?? 'unknown error'}`;
    case 'conflict':
      return `${formatSize(r.size)} · Already exists`;
    case 'skipped':
      return `${formatSize(r.size)} · Skipped`;
    case 'canceled':
      return `${formatSize(r.size)} · Canceled`;
    default:
      return `${formatSize(r.size)} · Waiting`;
  }
}

const pct = (a: number, b: number) => `${b > 0 ? Math.min(100, Math.round((a / b) * 100)) : 0}%`;

export function QueuePanel(props: { queue: UploadQueue; onClose: () => void }) {
  const q = props.queue;
  const [collapsed, setCollapsed] = createSignal(false, { ownedWrite: true });
  const stats = createMemo(() => (q.version(), q.stats()));
  const rows = createMemo(() => {
    q.version();
    const all = q.items.map(snap);
    const ordered = all.length > MAX_ROWS ? [...all].sort((a, b) => RANK[a.status] - RANK[b.status]) : all;
    return ordered.slice(0, MAX_ROWS);
  });
  const title = () => {
    const s = stats();
    if (s.busy) return `Uploading ${Math.min(s.started + 1, s.total)} of ${s.total}`;
    if (s.failed) return `${s.failed} upload${s.failed === 1 ? '' : 's'} failed`;
    return `Uploaded ${s.done} of ${s.total}`;
  };

  return (
    <div class="queue" role="region" aria-label="Uploads" data-busy={stats().busy ? '' : undefined}>
      <div class="q-h">
        <b>{title()}</b>
        <small>{stats().speed > 0 ? `${formatSize(stats().speed)}/s` : ''}</small>
        <button
          class="ibtn"
          aria-label={collapsed() ? 'Expand' : 'Collapse'}
          aria-expanded={collapsed() ? 'false' : 'true'}
          onClick={() => setCollapsed(!collapsed())}
        >
          <Icon name="chd" class={collapsed() ? 'up' : undefined} />
        </button>
        <Show when={!stats().busy}>
          <button class="ibtn" aria-label="Close uploads" onClick={() => props.onClose()}>
            <Icon name="close" />
          </button>
        </Show>
      </div>
      <div class="bar q-total" role="progressbar" aria-label="Total progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow={parseInt(pct(stats().loaded, stats().bytes))}>
        <i style={{ width: pct(stats().loaded, stats().bytes) }} />
      </div>
      <Show when={!collapsed()}>
        <div class="q-list">
          <For each={rows()} keyed={(r) => r.id}>
            {(r) => (
              <div class={'q-i' + (r().status === 'failed' ? ' err' : '')} data-status={r().status} data-id={r().id} data-resuming={r().resuming ? '' : undefined}>
                <KindIcon kind={r().kind} />
                <div class="qn" title={r().name}>
                  {r().name}
                </div>
                <div class="st">
                  <Show when={r().status === 'done'}>
                    <span class="ok">
                      <Icon name="check" />
                    </span>
                  </Show>
                  <Show when={r().status === 'uploading' || r().status === 'waiting'}>
                    <button class="ibtn" aria-label={`Cancel upload of ${r().name}`} onClick={() => q.cancel(r().id)}>
                      <Icon name="close" />
                    </button>
                  </Show>
                  <Show when={r().status === 'failed' || r().status === 'canceled'}>
                    <button class="btn" onClick={() => q.retry(r().id)}>
                      Retry
                    </button>
                  </Show>
                </div>
                <div class="qs">{statusText(r())}</div>
                <Show when={r().status === 'uploading'}>
                  <div class="bar">
                    <i style={{ width: pct(r().loaded, r().size) }} />
                  </div>
                </Show>
              </div>
            )}
          </For>
          <Show when={q.items.length > MAX_ROWS && (q.version(), true)}>
            <div class="q-more">and {(q.items.length - MAX_ROWS).toLocaleString()} more</div>
          </Show>
        </div>
      </Show>
      <div class="q-f">
        <span>
          {stats().done} of {stats().total} files · {formatSize(stats().bytes)}
        </span>
        <Show when={stats().busy}>
          <button class="btn" onClick={() => q.cancelAll()}>
            Cancel all
          </button>
        </Show>
      </div>
    </div>
  );
}
