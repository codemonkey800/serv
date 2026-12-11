import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { settle } from '../browser/testutil';
import { ToastHost } from '../lib/toast';
import { TextDialog } from './TextDialog';
import type { TextDialogProps } from './TextDialog';

afterEach(() => {
  vi.restoreAllMocks();
});

function mount(over: Partial<TextDialogProps> = {}) {
  const onSubmit = vi.fn<TextDialogProps['onSubmit']>(() => Promise.resolve());
  const onClose = vi.fn();
  const props: TextDialogProps = {
    title: 'New paste',
    submit: 'Save paste',
    textLabel: 'Text',
    name: { label: 'File name', hint: () => 'A hint' },
    onSubmit,
    onClose,
    ...over,
  };
  const r = render(() => (
    <>
      <TextDialog {...props} />
      <ToastHost />
    </>
  ));
  return { ...r, onSubmit, onClose };
}

const area = () => screen.getByLabelText('Text') as HTMLTextAreaElement;
const nameField = () => screen.getByLabelText('File name') as HTMLInputElement;
const saveBtn = () => screen.getByRole('button', { name: 'Save paste' }) as HTMLButtonElement;
const hint = (c: HTMLElement) => c.querySelector('.hint')!;
const type = async (el: HTMLElement, value: string) => {
  fireEvent.input(el, { target: { value } });
  await settle();
};

describe('TextDialog', () => {
  it('focuses the text box on open', async () => {
    mount();
    await settle();
    expect(document.activeElement).toBe(area());
  });

  it('disables submit until text is typed, unless allowEmpty', async () => {
    const a = mount();
    await settle();
    expect(saveBtn().disabled).toBe(true);
    await type(area(), '   \n');
    expect(saveBtn().disabled).toBe(true);
    await type(area(), 'hello');
    expect(saveBtn().disabled).toBe(false);
    a.unmount();

    mount({ allowEmpty: true });
    await settle();
    expect(saveBtn().disabled).toBe(false);
  });

  it('submits the raw name and text, then closes', async () => {
    const { onSubmit, onClose } = mount();
    await settle();
    await type(area(), '  héllo\nworld  ');
    await type(nameField(), ' notes ');
    fireEvent.click(saveBtn());
    await settle();
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit).toHaveBeenCalledWith({ name: ' notes ', text: '  héllo\nworld  ' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('keeps the dialog and the text on a rejection, shows the message, and a retry works', async () => {
    const onSubmit = vi
      .fn<TextDialogProps['onSubmit']>()
      .mockRejectedValueOnce(new Error('Disk is full'))
      .mockResolvedValueOnce(undefined);
    const { container, onClose } = mount({ onSubmit });
    await settle();
    await type(area(), 'keep me');
    await type(nameField(), 'n');
    fireEvent.click(saveBtn());
    await settle();
    expect(onClose).not.toHaveBeenCalled();
    expect(area().value).toBe('keep me');
    expect(nameField().value).toBe('n');
    expect(hint(container).textContent).toContain('Disk is full');
    expect(hint(container).classList.contains('err')).toBe(true);
    expect(container.querySelector('.toast.error')?.textContent).toContain('Disk is full');
    expect(saveBtn().disabled).toBe(true);

    // An edit clears the server error.
    await type(area(), 'keep me!');
    expect(hint(container).classList.contains('err')).toBe(false);
    fireEvent.click(saveBtn());
    await settle();
    expect(onSubmit).toHaveBeenCalledTimes(2);
    expect(onSubmit).toHaveBeenLastCalledWith({ name: 'n', text: 'keep me!' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('shows name and text errors and disables submit, else the name hint', async () => {
    const { container } = mount({
      name: {
        label: 'File name',
        error: (t) => (t.includes('/') ? 'No slashes' : null),
        hint: (t) => `Saves as ${t || 'default'}`,
      },
      textError: (t) => (t.length > 5 ? 'Too long' : null),
    });
    await settle();
    await type(area(), 'abc');
    expect(hint(container).textContent).toBe('Saves as default');
    await type(nameField(), 'a/b');
    expect(hint(container).textContent).toContain('No slashes');
    expect(nameField().getAttribute('aria-invalid')).toBe('true');
    expect(saveBtn().disabled).toBe(true);
    await type(nameField(), 'ab');
    expect(hint(container).textContent).toBe('Saves as ab');
    expect(saveBtn().disabled).toBe(false);
    await type(area(), 'abcdefg');
    expect(hint(container).textContent).toContain('Too long');
    expect(area().getAttribute('aria-invalid')).toBe('true');
    expect(saveBtn().disabled).toBe(true);
  });

  it('saves on mod+Enter in the text box, and plain Enter does not', async () => {
    const { onSubmit } = mount();
    await settle();
    await type(area(), 'x');
    fireEvent.keyDown(area(), { key: 'Enter' });
    await settle();
    expect(onSubmit).not.toHaveBeenCalled();
    fireEvent.keyDown(area(), { key: 'Enter', ctrlKey: true });
    await settle();
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it('also saves on Cmd+Enter', async () => {
    const { onSubmit } = mount();
    await settle();
    await type(area(), 'x');
    fireEvent.keyDown(area(), { key: 'Enter', metaKey: true });
    await settle();
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it('saves on Enter in the name field through the form', async () => {
    const { onSubmit, container } = mount();
    await settle();
    await type(area(), 'x');
    fireEvent.submit(container.querySelector('form')!);
    await settle();
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it('ignores a second submit while busy', async () => {
    let done!: () => void;
    const onSubmit = vi.fn<TextDialogProps['onSubmit']>(() => new Promise<void>((r) => (done = r)));
    const { onClose } = mount({ onSubmit });
    await settle();
    await type(area(), 'x');
    fireEvent.keyDown(area(), { key: 'Enter', ctrlKey: true });
    fireEvent.keyDown(area(), { key: 'Enter', ctrlKey: true });
    flush();
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(saveBtn().disabled).toBe(true);
    done();
    await settle();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('ignores Cancel, Escape and outside presses while a save runs, then closes when it settles', async () => {
    let done!: () => void;
    const onSubmit = vi.fn<TextDialogProps['onSubmit']>(() => new Promise<void>((r) => (done = r)));
    const { container, onClose } = mount({ onSubmit });
    await settle();
    await type(area(), 'x');
    fireEvent.click(saveBtn());
    flush();
    const cancel = screen.getByRole('button', { name: 'Cancel' }) as HTMLButtonElement;
    expect(cancel.disabled).toBe(true);
    fireEvent.click(cancel);
    fireEvent.keyDown(area(), { key: 'Escape' });
    fireEvent.mouseDown(container.querySelector('.scrim')!);
    expect(onClose).not.toHaveBeenCalled();
    done();
    await settle();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('closes on Escape and Cancel', async () => {
    const a = mount();
    await settle();
    await type(area(), 'typed');
    fireEvent.keyDown(area(), { key: 'Escape' });
    expect(a.onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(a.onClose).toHaveBeenCalledTimes(2);
  });

  it('closes on an outside press only while the text is untouched', async () => {
    const { container, onClose } = mount();
    await settle();
    const scrim = container.querySelector('.scrim')!;
    fireEvent.mouseDown(container.querySelector('form')!);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.mouseDown(scrim);
    expect(onClose).toHaveBeenCalledTimes(1);
    await type(area(), 'typed');
    fireEvent.mouseDown(scrim);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('measures "untouched" against initialText', async () => {
    const { container, onClose } = mount({ initialText: 'seed' });
    await settle();
    expect(area().value).toBe('seed');
    const scrim = container.querySelector('.scrim')!;
    fireEvent.mouseDown(scrim);
    expect(onClose).toHaveBeenCalledTimes(1);
    await type(area(), 'seed2');
    fireEvent.mouseDown(scrim);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('evaluates textError once per edit, not once per read', async () => {
    const textError = vi.fn((t: string) => (t.length > 5 ? 'Too long' : null));
    mount({ textError });
    await settle();
    await type(area(), 'abc');
    const n = textError.mock.calls.length;
    await type(area(), 'abcd');
    expect(textError.mock.calls.length - n).toBe(1);
  });

  it('renders no name field without `name`, and submits an empty name', async () => {
    const { onSubmit, container } = mount({ name: undefined });
    await settle();
    expect(container.querySelector('input.inp')).toBeNull();
    await type(area(), 'body');
    fireEvent.click(saveBtn());
    await settle();
    expect(onSubmit).toHaveBeenCalledWith({ name: '', text: 'body' });
  });
});
