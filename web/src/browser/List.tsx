import { For, Show } from '@solidjs/web';
import { createSignal, onCleanup } from 'solid-js';
import { observeElementRect } from '@tanstack/virtual-core';
import type { Entry } from '../api/types';
import { browseUrl, viewUrl } from '../app/router';
import { formatRelativeTime, formatSize } from '../lib/format';
import { Icon, KindIcon } from '../lib/icons';
import { createVirtualizer } from '../lib/virtual';
import { rowSlot } from './hooks';
import { LinkTarget } from './LinkTarget';
import { browserOrder, kindLabel, sortBy, type SortKey } from './order';
import {
  ab,
  checkboxHandlers,
  INITIAL_RECT,
  NARROW,
  pointerHandlers,
  sizeText,
  type ViewProps,
} from './shared';
import { sizes } from './sizes';

/** Height of the sticky column header. */
const HEAD = 36;

function FolderSize(props: { path: string }) {
  const release = sizes.want(props.path);
  onCleanup(release);
  const r = () => sizes.get(props.path);
  return (
    <Show when={r() !== undefined} fallback={<i class="spin" role="status" aria-label="Calculating size" />}>
      {sizeText(r() ?? null)}
    </Show>
  );
}

function Head(props: { acts: boolean; view: ViewProps }) {
  const col = (key: SortKey, label: string, cls?: string) => {
    const on = () => browserOrder().sort.key === key;
    const desc = () => browserOrder().sort.dir === 'desc';
    return (
      <button
        class={(on() ? 'on ' : '') + (cls ?? '')}
        aria-label={`Sort by ${label}`}
        aria-sort={on() ? (desc() ? 'descending' : 'ascending') : undefined}
        onClick={() => sortBy(key)}
      >
        {label}
        <Show when={on()}>
          <Icon name="chd" class={desc() ? undefined : 'up'} />
        </Show>
      </button>
    );
  };
  return (
    <div class="lg" role="row">
      <span class="c-ico">
        <button
          type="button"
          class={props.view.allChecked() === 'false' ? 'chk' : 'chk on'}
          role="checkbox"
          aria-label="Select all"
          aria-checked={props.view.allChecked()}
          onClick={() => props.view.toggleAll()}
        >
          <Show when={props.view.allChecked() === 'true'}>
            <Icon name="check" />
          </Show>
        </button>
      </span>
      {col('name', 'Name')}
      <span class="r hide-sm">{col('size', 'Size', 'r')}</span>
      {col('mtime', 'Modified', 'hide-sm')}
      {col('kind', 'Kind', 'hide-sm')}
      <Show when={props.acts}>
        <span class="hide-sm" />
      </Show>
    </div>
  );
}

export function List(props: ViewProps) {
  let scrollEl: HTMLDivElement | undefined;
  const [width, setWidth] = createSignal(INITIAL_RECT.width, { ownedWrite: true });
  const narrow = () => width() <= NARROW;
  const rowH = () => (narrow() ? 56 : 42);

  const v = createVirtualizer(() => {
    const list = props.entries();
    const h = rowH();
    return {
      count: list.length,
      getScrollElement: () => scrollEl ?? null,
      estimateSize: () => h,
      getItemKey: (i: number) => list[i]?.path ?? i,
      overscan: 10,
      scrollMargin: HEAD,
      scrollPaddingStart: HEAD,
      initialRect: INITIAL_RECT,
      observeElementRect: (inst, cb) =>
        observeElementRect(inst, (r) => {
          if (r.width) setWidth(r.width);
          cb(r);
        }),
    };
  });

  props.bind({
    scrollTo: (i) => v.scrollToIndex(i, { align: 'auto' }),
    columns: () => 1,
  });

  return (
    <div
      class={rowSlot()?.actions ? 'scroll w' : 'scroll'}
      ref={(el) => (scrollEl = el)}
      data-view="list"
      data-selecting={props.selecting() ? '' : undefined}
    >
      <div>
        <Head acts={!!rowSlot()?.actions} view={props} />
        <div
          class="vlist"
          role="listbox"
          aria-label="Files"
          aria-multiselectable="true"
          data-multi={props.multiple() ? '' : undefined}
          style={{ height: `${v.totalSize()}px` }}
        >
          <For each={v.items()} keyed={(it) => it.key}>
            {(item) => {
              const i = () => item().index;
              const e = (): Entry | undefined => props.entries()[i()];
              return (
                <Show when={e()}>
                  {(entry) => (
                    <Row
                      entry={entry()}
                      index={i()}
                      top={item().start - HEAD}
                      selected={props.isSelected(entry().path)}
                      cursor={props.cursorIndex() === i()}
                      props={props}
                    />
                  )}
                </Show>
              );
            }}
          </For>
        </div>
      </div>
      {props.after?.()}
    </div>
  );
}

/** The name anchor. A symlink's mark sits beside it, never inside, so the mark can't be clipped. */
function NameLink(p: { entry: Entry }) {
  return (
    <a class="nm" href={p.entry.isDir ? browseUrl(p.entry.path) : viewUrl(p.entry.path)} tabindex="-1">
      {p.entry.name}
    </a>
  );
}

function Row(p: { entry: Entry; index: number; top: number; selected: boolean; cursor: boolean; props: ViewProps }) {
  const h = pointerHandlers(() => p.index, p.props);
  const slot = rowSlot;
  const meta = () =>
    (p.entry.isDir ? '' : formatSize(p.entry.size) + ' · ') + formatRelativeTime(p.entry.mtime);
  return (
    <div
      class={
        'row' +
        (p.selected ? ' sel' : '') +
        (p.cursor ? ' cur' : '') +
        (p.entry.isDir ? ' fold' : '') +
        (p.entry.hidden ? ' dim' : '') +
        (slot()?.dropTarget?.(p.entry.path) ? ' drop-to' : '')
      }
      draggable={slot()?.draggable?.(p.entry) ? 'true' : undefined}
      role="option"
      aria-selected={ab(p.selected)}
      data-index={p.index}
      data-path={p.entry.path}
      style={{ transform: `translateY(${p.top}px)` }}
      onPointerDown={h.onPointerDown}
      onClick={h.onClick}
      onDblClick={h.onDblClick}
      onContextMenu={h.onContextMenu}
      onDragStart={h.onDragStart}
    >
      <div class="c-ico">
        <KindIcon kind={p.entry.isDir ? 'directory' : p.entry.kind} />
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
      </div>
      <div class="c-name">
        <Show
          when={slot()?.editing?.(p.entry.path) && slot()?.editor}
          fallback={
            <Show when={p.entry.isSymlink} fallback={<NameLink entry={p.entry} />}>
              <span class="nml">
                <NameLink entry={p.entry} />
                <LinkTarget entry={p.entry} />
              </span>
            </Show>
          }
        >
          {(ed) => ed()(p.entry)}
        </Show>
        <span class="meta-sm">{meta()}</span>
      </div>
      <div class="c-size hide-sm">
        <Show when={p.entry.isDir} fallback={formatSize(p.entry.size)}>
          <FolderSize path={p.entry.path} />
        </Show>
      </div>
      <div class="c-mod hide-sm">{formatRelativeTime(p.entry.mtime)}</div>
      <div class="c-kind hide-sm">{kindLabel(p.entry)}</div>
      <Show when={slot()?.actions}>
        {(acts) => (
          <div
            class="c-acts hide-sm"
            onDblClick={(e: MouseEvent) => e.stopPropagation()}
            // Space presses the focused button; it must not reach the browser's toggle shortcut.
            onKeyDown={(e: KeyboardEvent) => e.key === ' ' && e.stopPropagation()}
          >
            {acts()(p.entry)}
          </div>
        )}
      </Show>
    </div>
  );
}
