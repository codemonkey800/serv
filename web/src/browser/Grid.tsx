import { For, Show } from '@solidjs/web';
import { createSignal, onCleanup } from 'solid-js';
import { observeElementRect } from '@tanstack/virtual-core';
import { currentInfo } from '../api/info';
import type { Entry } from '../api/types';
import { isServUrl } from '../app/prefix';
import { browseUrl, viewUrl } from '../app/router';
import { formatRelativeTime, formatSize } from '../lib/format';
import { Icon, KindIcon } from '../lib/icons';
import { createVirtualizer } from '../lib/virtual';
import { MoreButton } from './EntryMenu';
import { rowSlot } from './hooks';
import { LinkTarget } from './LinkTarget';
import {
  ab,
  checkboxHandlers,
  INITIAL_RECT,
  NARROW,
  pointerHandlers,
  sizeText,
  thumbSrc,
  type ViewProps,
} from './shared';
import { markThumbFailed, sizes, thumbFailed } from './sizes';

/** Tile text block: padding, name and meta lines, and the border. */
const TILE_CHROME = 8 + 8 + 42 + 12 + 2;

/** Widest the tiles spread, matching `--content-max` in tokens.css. Past it the side gutters grow. */
export const CONTENT_MAX = 1600;

export interface GridMetrics {
  cols: number;
  gap: number;
  pad: number;
  rowH: number;
  thumbH: number;
}

/** Column count and row height for a scroll width, matching the mockup's auto-fill grid. */
export function gridMetrics(width: number): GridMetrics {
  const narrow = width <= NARROW;
  const min = narrow ? 140 : 184;
  const gap = narrow ? 12 : 16;
  const pad = gap;
  const inner = Math.max(0, Math.min(width, CONTENT_MAX) - 2 * pad);
  const cols = Math.max(1, Math.floor((inner + gap) / (min + gap)));
  const tileW = (inner - (cols - 1) * gap) / cols;
  const thumbH = Math.round(Math.max(0, tileW - 16) * 0.75);
  return { cols, gap, pad, thumbH, rowH: thumbH + TILE_CHROME + gap };
}

function FolderMeta(props: { entry: Entry }) {
  const release = sizes.want(props.entry.path);
  onCleanup(release);
  const r = () => sizes.get(props.entry.path);
  return (
    <>
      {r() === undefined ? 'Calculating…' : sizeText(r() ?? null)} · {formatRelativeTime(props.entry.mtime)}
    </>
  );
}

function Thumb(props: { entry: Entry; height: number }) {
  const src = () => {
    const s = thumbSrc(props.entry, currentInfo());
    return s && !thumbFailed(props.entry.path) ? s : null;
  };
  // Cover art is optional, so an audio tile keeps its icon under the picture.
  const under = () => props.entry.kind === 'audio';
  const icon = () => !src() || under();
  return (
    <div
      class={'thumb' + (props.entry.isDir ? ' fold' : icon() ? ' ico' : '')}
      style={{ height: `${props.height}px` }}
    >
      <Show when={icon()}>
        <KindIcon kind={props.entry.isDir ? 'directory' : props.entry.kind} class="xl" />
      </Show>
      <Show when={src()}>
        {(s) => (
          <img
            src={s()}
            alt=""
            class={isServUrl(s()) ? undefined : 'raw'}
            loading="lazy"
            decoding="async"
            draggable={false}
            onError={() => markThumbFailed(props.entry.path)}
          />
        )}
      </Show>
    </div>
  );
}

function Tile(p: {
  entry: Entry;
  index: number;
  selected: boolean;
  cursor: boolean;
  thumbH: number;
  props: ViewProps;
}) {
  const h = pointerHandlers(() => p.index, p.props);
  return (
    <div
      class={
        'tile' +
        (p.selected ? ' sel' : '') +
        (p.cursor ? ' cur' : '') +
        (p.entry.hidden ? ' dim' : '') +
        (rowSlot()?.dropTarget?.(p.entry.path) ? ' drop-to' : '')
      }
      draggable={rowSlot()?.draggable?.(p.entry) ? 'true' : undefined}
      role="option"
      aria-selected={ab(p.selected)}
      data-index={p.index}
      data-path={p.entry.path}
      onPointerDown={h.onPointerDown}
      onClick={h.onClick}
      onDblClick={h.onDblClick}
      onContextMenu={h.onContextMenu}
      onDragStart={h.onDragStart}
    >
      <Thumb entry={p.entry} height={p.thumbH} />
      {/* after the thumbnail, so it paints over it */}
      <button
        type="button"
        class={p.selected ? 'chk on' : 'chk'}
        tabindex="-1"
        aria-hidden="true"
        {...checkboxHandlers(() => p.index, p.props)}
      >
        <Show when={p.selected}>
          <Icon name="check" />
        </Show>
      </button>
      <div class="tn">
        <a href={p.entry.isDir ? browseUrl(p.entry.path) : viewUrl(p.entry.path)} tabindex="-1">
          <b>{p.entry.name}</b>
        </a>
        <small>
          <LinkTarget entry={p.entry} />
          <Show when={!p.entry.linkTarget}>
            <Show
              when={p.entry.isDir}
              fallback={`${formatSize(p.entry.size)} · ${formatRelativeTime(p.entry.mtime)}`}
            >
              <FolderMeta entry={p.entry} />
            </Show>
          </Show>
        </small>
      </div>
      {/* last, so a screen reader reads the name first; it is placed over the thumbnail by CSS */}
      <MoreButton
        entry={p.entry}
        open={(anchor) => {
          p.props.contextSelect(p.index);
          p.props.menu(p.index, anchor);
        }}
      />
    </div>
  );
}

export function Grid(props: ViewProps) {
  let scrollEl: HTMLDivElement | undefined;
  const [width, setWidth] = createSignal(INITIAL_RECT.width, { ownedWrite: true });
  const m = () => gridMetrics(width());

  const v = createVirtualizer(() => {
    const { cols, rowH, pad } = m();
    return {
      count: Math.ceil(props.entries().length / cols),
      getScrollElement: () => scrollEl ?? null,
      estimateSize: () => rowH,
      overscan: 3,
      paddingStart: pad,
      paddingEnd: pad,
      scrollPaddingStart: pad,
      scrollPaddingEnd: pad,
      initialRect: INITIAL_RECT,
      observeElementRect: (inst, cb) =>
        observeElementRect(inst, (r) => {
          if (r.width) setWidth(r.width);
          cb(r);
        }),
    };
  });

  props.bind({
    scrollTo: (i) => v.scrollToIndex(Math.floor(i / m().cols), { align: 'auto' }),
    columns: () => m().cols,
  });

  const rowEntries = (r: number) => {
    const { cols } = m();
    const out: number[] = [];
    const n = props.entries().length;
    for (let i = r * cols; i < Math.min(n, (r + 1) * cols); i++) out.push(i);
    return out;
  };

  return (
    <div
      class="scroll"
      ref={(el) => (scrollEl = el)}
      data-view="grid"
      data-selecting={props.selecting() ? '' : undefined}
    >
      <div
        class="vgrid"
        role="listbox"
        aria-label="Files"
        aria-multiselectable="true"
        data-multi={props.multiple() ? '' : undefined}
        style={{ height: `${v.totalSize()}px` }}
      >
        <For each={v.items()} keyed={(it) => it.index}>
          {(item) => (
            <div
              class="grow"
              style={{
                transform: `translateY(${item().start}px)`,
                height: `${m().rowH - m().gap}px`,
                left: `calc(${m().pad}px + var(--gut-l))`,
                right: `calc(${m().pad}px + var(--gut-r))`,
                'grid-template-columns': `repeat(${m().cols}, minmax(0, 1fr))`,
                gap: `${m().gap}px`,
              }}
            >
              <For each={rowEntries(item().index)} keyed={(i) => props.entries()[i]?.path ?? i}>
                {(i) => (
                  <Show when={props.entries()[i()]}>
                    {(entry) => (
                      <Tile
                        entry={entry()}
                        index={i()}
                        selected={props.isSelected(entry().path)}
                        cursor={props.cursorIndex() === i()}
                        thumbH={m().thumbH}
                        props={props}
                      />
                    )}
                  </Show>
                )}
              </For>
            </div>
          )}
        </For>
      </div>
      {props.after?.()}
    </div>
  );
}
