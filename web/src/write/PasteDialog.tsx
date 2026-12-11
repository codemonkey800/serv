// New paste: the paste rules around the generic text dialog.
import { tooLargeMessage } from './uploads';
import { nameError } from './names';
import { pasteName, timestampName } from './paste';
import { TextDialog } from './TextDialog';

const utf8 = new TextEncoder();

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
      textError={(t) =>
        typeof props.maxUpload === 'number' && utf8.encode(t).length > props.maxUpload
          ? tooLargeMessage(props.maxUpload)
          : null
      }
      onSubmit={({ name, text }) => props.onSave(pasteName(name, fallback), text)}
      onClose={props.onClose}
    />
  );
}
