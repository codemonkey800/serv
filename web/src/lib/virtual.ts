import { createEffect, createSignal, onCleanup, onSettled, type Accessor } from 'solid-js';
import {
  Virtualizer,
  elementScroll,
  observeElementOffset,
  observeElementRect,
  type VirtualItem,
  type VirtualizerOptions,
} from '@tanstack/virtual-core';

export type { VirtualItem };

export interface VirtualOptions
  extends Omit<
    VirtualizerOptions<HTMLElement, HTMLElement>,
    'observeElementRect' | 'observeElementOffset' | 'scrollToFn'
  > {
  // The three observers default to the DOM ones. Tests override them.
  observeElementRect?: VirtualizerOptions<HTMLElement, HTMLElement>['observeElementRect'];
  observeElementOffset?: VirtualizerOptions<HTMLElement, HTMLElement>['observeElementOffset'];
  scrollToFn?: VirtualizerOptions<HTMLElement, HTMLElement>['scrollToFn'];
}

export interface SolidVirtualizer {
  /** The rows to render now. Reactive. */
  items: Accessor<VirtualItem[]>;
  /** Height (or width, when horizontal) of the whole list. Reactive. */
  totalSize: Accessor<number>;
  /** Ref callback for rows with dynamic height. The row needs a `data-index` attribute. */
  measureElement: (el: HTMLElement | null) => void;
  scrollToIndex: Virtualizer<HTMLElement, HTMLElement>['scrollToIndex'];
  scrollToOffset: Virtualizer<HTMLElement, HTMLElement>['scrollToOffset'];
  virtualizer: Virtualizer<HTMLElement, HTMLElement>;
}

/**
 * Solid wrapper for @tanstack/virtual-core. `opts` is read reactively, so `count`, `lanes` and
 * `estimateSize` can change. Set `lanes` for a grid, and use `measureElement` for dynamic rows.
 */
export function createVirtualizer(opts: () => VirtualOptions): SolidVirtualizer {
  const resolveOpts = (o: VirtualOptions): VirtualizerOptions<HTMLElement, HTMLElement> => ({
    observeElementRect,
    observeElementOffset,
    scrollToFn: elementScroll,
    ...o,
    onChange: (v, sync) => {
      publish(v);
      o.onChange?.(v, sync);
    },
  });

  // ownedWrite: virtual-core notifies from inside the effect below.
  // Initial rows come from initialRect, so the first render needs no DOM and no signal writes.
  const virtualizer = new Virtualizer<HTMLElement, HTMLElement>(resolveOpts(opts()));
  const [items, setItems] = createSignal<VirtualItem[]>(virtualizer.getVirtualItems(), {
    ownedWrite: true,
  });
  const [totalSize, setTotalSize] = createSignal(virtualizer.getTotalSize(), { ownedWrite: true });

  function publish(v: Virtualizer<HTMLElement, HTMLElement>) {
    setItems(v.getVirtualItems());
    setTotalSize(v.getTotalSize());
  }
  // Subscribe to the scroll element once it exists.
  onSettled(() => {
    const stop = virtualizer._didMount();
    virtualizer._willUpdate();
    publish(virtualizer);
    return stop;
  });

  createEffect(
    () => opts(),
    (o) => {
      virtualizer.setOptions(resolveOpts(o));
      virtualizer._willUpdate();
      virtualizer.measure();
      publish(virtualizer);
    },
  );

  return {
    items,
    totalSize,
    measureElement: (el) => virtualizer.measureElement(el),
    scrollToIndex: (...a) => virtualizer.scrollToIndex(...a),
    scrollToOffset: (...a) => virtualizer.scrollToOffset(...a),
    virtualizer,
  };
}
