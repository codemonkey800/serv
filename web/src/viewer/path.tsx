import { For, Show } from '@solidjs/web';
import { createEffect, createSignal } from 'solid-js';
import { type Crumb, useFold } from '../app/crumbs';
import { browseUrl } from '../app/router';
import { useDismiss } from '../lib/dismiss';
import { Icon } from '../lib/icons';

/**
 * The path on a phone: one line cut from the left, that opens a popover with the whole path as
 * links and the file's full name. The popover floats, so it never moves the page.
 */
export function PathButton(props: { items: Crumb[]; home: boolean; name: string }) {
  const [open, setOpen] = createSignal(false, { ownedWrite: true });
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  let box: HTMLSpanElement | undefined;
  let ghost: HTMLSpanElement | undefined;
  const folded = useFold(
    () => props.items,
    () => box,
    () => ghost,
  );
  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  useDismiss(open, () => root, close);
  createEffect(
    () => [props.items, props.name],
    () => {
      setOpen(false);
    },
  );

  const full = () => (props.home ? '/' : '') + props.items.map((c) => c.name).join('/');
  const shown = () =>
    (folded() > 0 ? '…/' : props.home ? '/' : '') +
    props.items
      .slice(folded())
      .map((c) => c.name)
      .join('/');

  return (
    <div class="pop vpath-m" ref={root}>
      <button
        ref={trigger}
        class="vpath-b"
        aria-haspopup="dialog"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label={`Path: ${full()}`}
        onClick={() => setOpen(!open())}
      >
        {/* The line reads right to left so CSS cuts its left end; bdi keeps the text in order. */}
        <span class="vpath-t" ref={(el) => (box = el)}>
          <bdi dir="ltr">{shown()}</bdi>
          <span class="ghost" aria-hidden="true">
            <span ref={(el) => (ghost = el)}>
              <span data-n={props.home ? '/' : ''} />
              <span data-n="…/" />
              <For each={props.items}>
                {(c, i) => <span data-n={c.name + (i() < props.items.length - 1 ? '/' : '')} />}
              </For>
            </span>
          </span>
        </span>
      </button>
      <Show when={open()}>
        <div class="menu vpath-full" role="dialog" aria-label="Full path">
          <Show when={props.home}>
            <a class="crumb" href={browseUrl('/')} aria-label="Root" onClick={() => close()}>
              <Icon name="home" />
            </a>
          </Show>
          <For each={props.items}>
            {(c, i) => (
              <>
                <Show when={props.home || i() > 0}>
                  <Icon name="chr" />
                </Show>
                <a class="crumb" href={c.href} onClick={() => close()}>
                  {c.name}
                </a>
              </>
            )}
          </For>
          <Icon name="chr" />
          <span class="crumb cur">{props.name}</span>
        </div>
      </Show>
    </div>
  );
}
