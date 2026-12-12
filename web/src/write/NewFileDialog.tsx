// New file: the name and size rules around the generic text dialog. Text is optional: an empty file is fine.
import { formatSize } from '../lib/format';
import { byteLength } from '../viewers/edit/text';
import { nameError } from './names';
import { TextDialog } from './TextDialog';

/** Whether `t` is over `max` bytes in UTF-8. A UTF-16 unit is at most 3 bytes, so only the middle band needs encoding. */
function tooLarge(t: string, max: number | null | undefined): boolean {
  if (typeof max !== 'number') return false;
  if (t.length > max) return true;
  if (t.length * 3 <= max) return false;
  return byteLength(t) > max;
}

export function NewFileDialog(props: {
  dir: string;
  /** Names in the folder, to say when the name is taken. */
  siblings: readonly string[];
  /** `info.maxEdit`. */
  maxEdit: number | null | undefined;
  onSave: (name: string, text: string) => Promise<unknown>;
  onClose: () => void;
}) {
  return (
    <TextDialog
      title="New file"
      intro={
        <>
          Create a text file in <span class="path">{props.dir}</span>.
        </>
      }
      submit="Create file"
      textLabel="Text"
      textPlaceholder="Optional: type the first lines"
      allowEmpty
      name={{
        label: 'File name',
        placeholder: 'notes.md',
        error: (t) => nameError(t, props.siblings, 'file'),
        hint: () => <>Saved exactly as typed.</>,
      }}
      textError={(t) =>
        tooLarge(t, props.maxEdit) ? `Too large. The edit limit is ${formatSize(props.maxEdit as number)}.` : null
      }
      onSubmit={({ name, text }) => props.onSave(name, text)}
      onClose={props.onClose}
    />
  );
}
