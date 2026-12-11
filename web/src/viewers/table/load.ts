import { UI_HEADERS } from '../../api/client';
import { preloadedText } from '../../viewer/preload';

export interface LoadedText {
  text: string;
  /** Only the first `max` bytes were read. */
  truncated: boolean;
}

/**
 * The file's text: the frame's preload when there is one, else a fetch. Files over `max` bytes
 * fetch only their first `max` bytes with a Range request, and are cut there if the server sends
 * the whole body anyway.
 */
export async function loadText(src: string, size: number, max = Infinity): Promise<LoadedText> {
  if (size <= max) {
    const pre = preloadedText(src);
    if (pre) {
      try {
        return { text: await pre, truncated: false };
      } catch {
        // the preload failed; fetch it here
      }
    }
  }
  const big = size > max;
  const res = await fetch(src, { headers: big ? { ...UI_HEADERS, Range: `bytes=0-${max - 1}` } : UI_HEADERS });
  if (!res.ok) throw new Error(`Couldn't load the file (HTTP ${res.status}).`);
  if (!big) return { text: await res.text(), truncated: false };
  let buf = new Uint8Array(await res.arrayBuffer());
  if (buf.byteLength > max) buf = buf.subarray(0, max);
  return { text: new TextDecoder().decode(buf), truncated: true };
}
