// New paste: the paste rules around the generic text dialog.
import { tooLargeMessage } from './uploads';
import { nameError } from './names';
import { pasteName, timestampName } from './paste';
import { TextDialog } from './TextDialog';

const utf8 = new TextEncoder();

/** Whether `t` is over `max` bytes in UTF-8. A UTF-16 unit is at most 3 bytes, so only the middle band needs encoding. */
function tooLarge(t: string, max: number | null | undefined): boolean {
  if (typeof max !== 'number') return false;
  if (t.length > max) return true;
  if (t.length * 3 <= max) return false;
  return utf8.encode(t).length > max;
}

export function NewPasteDialog(props: {
  dir: string;
  /** Names in the folder, to say when the name is taken. */
  siblings: readonly string[];
  maxUpload: number | null | undefined;
  onSave: (name: string, text: string) => Promise<unknown>;
  onClose: () => void;
}) {
  // Fixed when the dialog opens, so the placeholder is the name that gets saved.
  const fallback = timestampName();
  return (
    <TextDialog
      title="New paste"
      intro={
        <>
          Save text as a .txt file in <span class="path">{props.dir}</span>.
        </>
      }
      submit="Save paste"
      textLabel="Text"
      textPlaceholder="Paste or type text"
      name={{
        label: 'File name',
        placeholder: fallback,
        error: (t) => nameError(pasteName(t, fallback), []),
        hint: (t) => {
          if (!t.trim()) return <>Optional. Left empty, the file is named by the time.</>;
          const final = pasteName(t, fallback);
          return props.siblings.includes(final) ? (
            <>“{final}” is taken, so this is saved as a numbered copy.</>
          ) : (
            <>Saves as “{final}”.</>
          );
        },
      }}
      textError={(t) => (tooLarge(t, props.maxUpload) ? tooLargeMessage(props.maxUpload as number) : null)}
      onSubmit={({ name, text }) => props.onSave(pasteName(name, fallback), text)}
      onClose={props.onClose}
    />
  );
}
