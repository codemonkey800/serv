import { render } from '@solidjs/testing-library';
import { Show } from '@solidjs/web';
import { createSignal, flush, onSettled } from 'solid-js';
import { describe, expect, it } from 'vitest';
import { Scrim } from './dialog';

function Field() {
  let input: HTMLInputElement | undefined;
  onSettled(() => input?.focus());
  return <input aria-label="name" ref={(el: HTMLInputElement) => (input = el)} />;
}

function setup() {
  const [open, setOpen] = createSignal(false);
  const [opener, setOpener] = createSignal(true);
  const view = render(() => (
    <>
      <Show when={opener()}>
        <button type="button">opener</button>
      </Show>
      <button type="button">other</button>
      <Show when={open()}>
        <Scrim onClose={() => setOpen(false)}>
          <Field />
        </Scrim>
      </Show>
    </>
  ));
  const button = (name: string) => view.getByRole('button', { name });
  button('opener').focus();
  setOpen(true);
  flush();
  expect(document.activeElement).toBe(view.getByRole('textbox', { name: 'name' }));
  const close = async () => {
    setOpen(false);
    flush();
    await Promise.resolve();
  };
  return { button, close, setOpener };
}

describe('Scrim', () => {
  it('gives focus back to what had it when the dialog closes', async () => {
    const { button, close } = setup();
    await close();
    expect(document.activeElement).toBe(button('opener'));
  });

  it('leaves focus alone when something else took it on the way', async () => {
    const { button, close } = setup();
    button('other').focus();
    await close();
    expect(document.activeElement).toBe(button('other'));
  });

  it('has nowhere to return it when the opener has gone', async () => {
    const { close, setOpener } = setup();
    setOpener(false);
    await close();
    expect(document.activeElement).toBe(document.body);
  });
});
