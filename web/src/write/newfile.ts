// New file: the save behind the "New file" dialog. It creates the file through the edit route, never replacing one.
import { invalidate } from '../api/cache';
import { editFile } from '../api/client';
import type { Entry } from '../api/types';
import { navigate, viewUrl } from '../app/router';
import type { BrowserHandle } from '../browser/hooks';

/**
 * Creates `name` in `dir` with `text`, failing when the name is taken, then opens it in the viewer.
 * The viewer's editor takes it from there.
 */
export async function createFile(
  h: BrowserHandle,
  dir: string,
  name: string,
  text: string,
  /** False once the dialog that asked for the save is gone: the file is still created, but nothing opens it. */
  stillOpen: () => boolean = () => true,
): Promise<Entry> {
  const { entry } = await editFile(dir, name, text, { onConflict: 'fail' });
  // The viewer reads the cached listing of the folder, so it must be fresh before navigating.
  invalidate(dir);
  if (h.dir() === dir) {
    await h.refresh();
    h.select(entry.path);
  }
  if (stillOpen()) navigate(viewUrl(entry.path));
  return entry;
}
