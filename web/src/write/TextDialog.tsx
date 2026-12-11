// A dialog around a multi-line text field and an optional name field. New paste uses it, and the
// editor and "New file" can build on it.
import { Show } from '@solidjs/web';
import type { JSX } from '@solidjs/web';
import { createMemo, createSignal, onSettled } from 'solid-js';
import { Icon } from '../lib/icons';
import { toast } from '../lib/toast';
import { errorText, Scrim } from './Dialogs';

export interface TextDialogProps {
  title: string;
  intro?: JSX.Element;
  /** The primary button's label. */
  submit: string;
  /** The name field. Omit it to edit text only (an existing file keeps its name). */
  name?: {
    label: string;
    initial?: string;
    placeholder?: string;
    /** Why the typed name can't be saved, or null. Checked on every keystroke. */
    error?: (typed: string) => string | null;
    /** The line under the field when there is no error. */
    hint?: (typed: string) => JSX.Element;
  };
  textLabel: string;
  textPlaceholder?: string;
  initialText?: string;
  /** Allow saving with no text. Default false. */
  allowEmpty?: boolean;
  /** Why this text can't be saved (for example over the upload limit), or null. */
  textError?: (text: string) => string | null;
  /** A rejection keeps the dialog open with the text intact, and shows its message. */
  onSubmit: (v: { name: string; text: string }) => Promise<unknown>;
  onClose: () => void;
}

export function TextDialog(props: TextDialogProps) {
  const [text, setText] = createSignal(props.initialText ?? '', { ownedWrite: true });
  const [name, setName] = createSignal(props.name?.initial ?? '', { ownedWrite: true });
  const [serverErr, setServerErr] = createSignal<string | null>(null, { ownedWrite: true });
  const [busy, setBusy] = createSignal(false, { ownedWrite: true });
  let area: HTMLTextAreaElement | undefined;
  // Signal writes are batched, so a second submit in the same tick would still read `busy()` as false.
  let inFlight = false;
  const id = `wtxt-${Math.random().toString(36).slice(2, 8)}`;

  const nameErr = () => (props.name?.error ? props.name.error(name()) : null);
  // Memoised: these are read several times per keystroke and each scans the whole text.
  const textErr = createMemo(() => (props.textError ? props.textError(text()) : null));
  const empty = createMemo(() => !props.allowEmpty && text().trim() === '');
  const err = () => serverErr() ?? nameErr() ?? textErr();
  const blocked = () => !!(nameErr() ?? textErr()) || empty();
  // A save in flight can't be cancelled, so the dialog stays until it settles.
  const close = () => {
    if (!busy()) props.onClose();
  };

  onSettled(() => area?.focus());

  const submit = (e?: Event) => {
    e?.preventDefault();
    if (inFlight || blocked()) return;
    inFlight = true;
    setBusy(true);
    props.onSubmit({ name: name(), text: text() }).then(
      () => props.onClose(),
      (x) => {
        const msg = errorText(x);
        setServerErr(msg);
        inFlight = false;
        setBusy(false);
        toast(msg, { kind: 'error' });
      },
    );
  };

  return (
    <Scrim
      onClose={close}
      onOutside={() => {
        if (text() === (props.initialText ?? '')) close();
      }}
    >
      <form class="dlg txt" role="dialog" aria-modal="true" aria-label={props.title} onSubmit={submit}>
        <h2>{props.title}</h2>
        <Show when={props.intro}>
          <p>{props.intro}</p>
        </Show>
        <textarea
          ref={(el: HTMLTextAreaElement) => (area = el)}
          class={'ta' + (textErr() ? ' err' : '')}
          value={text()}
          aria-label={props.textLabel}
          aria-invalid={textErr() ? 'true' : undefined}
          aria-describedby={id}
          placeholder={props.textPlaceholder}
          spellcheck={false}
          autocomplete="off"
          onInput={(e: InputEvent) => {
            setServerErr(null);
            setText((e.currentTarget as HTMLTextAreaElement).value);
          }}
          onKeyDown={(e: KeyboardEvent) => {
            if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
              e.preventDefault();
              submit();
            }
          }}
        />
        <Show when={props.name}>
          {(n) => (
            <input
              class={'inp' + (nameErr() ? ' err' : '')}
              value={name()}
              aria-label={n().label}
              aria-invalid={nameErr() ? 'true' : undefined}
              aria-describedby={id}
              placeholder={n().placeholder}
              autocomplete="off"
              spellcheck={false}
              onInput={(e: InputEvent) => {
                setServerErr(null);
                setName((e.currentTarget as HTMLInputElement).value);
              }}
            />
          )}
        </Show>
        <div class={'hint' + (err() ? ' err' : '')} id={id}>
          <Show when={err()} fallback={props.name?.hint?.(name())}>
            {(m) => (
              <>
                <Icon name="alert" />
                {m()}
              </>
            )}
          </Show>
        </div>
        <div class="acts">
          <button class="btn" type="button" disabled={busy()} onClick={close}>
            Cancel
          </button>
          <button class="btn pri" type="submit" disabled={busy() || !!err() || blocked()}>
            {props.submit}
          </button>
        </div>
      </form>
    </Scrim>
  );
}
