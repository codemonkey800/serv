// New paste: the name rules and the save, which goes through the upload route with keep-both.
import { invalidate } from '../api/cache';
import { upload } from '../api/client';
import { isApiError, ApiError } from '../api/error';
import { currentInfo } from '../api/info';
import type { Entry } from '../api/types';
import { navigate, viewUrl } from '../app/router';
import type { BrowserHandle } from '../browser/hooks';
import { toast } from '../lib/toast';
import { tooLargeMessage } from './uploads';

const pad = (n: number, w = 2) => String(n).padStart(w, '0');

/** `paste-YYYY-MM-DD-HHMMSS.txt` in local time: sorts by time and has no spaces or colons. */
export function timestampName(now = new Date()): string {
  const date = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
  const time = `${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  return `paste-${date}-${time}.txt`;
}

/** The trimmed name with `.txt` added unless it already ends in it (any case); `fallback` when empty. */
export function pasteName(typed: string, fallback: string): string {
  const t = typed.trim();
  if (!t) return fallback;
  return /\.txt$/i.test(t) ? t : `${t}.txt`;
}

/**
 * Saves `text` as `name` in `dir`, keeping both when the name is taken, then opens the new file in
 * the viewer. A paste is always a new file, so it never replaces one.
 */
export async function savePaste(
  h: BrowserHandle,
  dir: string,
  name: string,
  text: string,
  /** False once the dialog that asked for the save is gone: the file is still saved, but nothing opens it. */
  stillOpen: () => boolean = () => true,
): Promise<Entry> {
  let entry: Entry;
  try {
    entry = await upload(dir, name, new Blob([text], { type: 'text/plain;charset=utf-8' }), { onConflict: 'rename' });
  } catch (e) {
    if (isApiError(e) && e.code === 'too_large') {
      throw new ApiError('too_large', tooLargeMessage(currentInfo()?.maxUpload), e.status);
    }
    throw e;
  }
  // The viewer reads the cached listing of the folder, so it must be fresh before navigating.
  invalidate(dir);
  if (h.dir() === dir) {
    await h.refresh();
    h.select(entry.path);
  }
  if (entry.name !== name) toast(`Saved as “${entry.name}”.`);
  if (stillOpen()) navigate(viewUrl(entry.path));
  return entry;
}
