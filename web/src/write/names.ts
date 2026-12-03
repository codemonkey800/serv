import type { EntryKind } from '../api/types';

const utf8 = new TextEncoder();

/**
 * Why a single file or folder name is invalid, or null when the server should accept it. Mirrors
 * the server's `validate_name`; the server stays the authority. `existing` holds sibling names.
 */
export function nameError(name: string, existing: readonly string[] = [], what = 'item'): string | null {
  if (!name.trim()) return 'Enter a name.';
  if (name === '.' || name === '..') return `“${name}” isn't a valid name.`;
  if (/[/\\]/.test(name)) return "Slashes aren't allowed.";
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f-\u009f]/.test(name)) return "Control characters aren't allowed.";
  if (utf8.encode(name).length > 255) return 'That name is too long.';
  if (existing.includes(name)) return `A${/^[aeiou]/.test(what) ? 'n' : ''} ${what} named “${name}” already exists here.`;
  return null;
}

/** `photo.jpg` gives `photo (n).jpg`; a folder prefix and dotfiles are kept: `a/.env (n)`. */
export function keepBothName(rel: string, n: number): string {
  const slash = rel.lastIndexOf('/');
  const prefix = rel.slice(0, slash + 1);
  const base = rel.slice(slash + 1);
  const dot = base.lastIndexOf('.');
  const [stem, ext] = dot > 0 ? [base.slice(0, dot), base.slice(dot)] : [base, ''];
  return `${prefix}${stem} (${n})${ext}`;
}

/** Length of the name without its extension, for selecting the stem in a rename field. */
export function stemLength(name: string, isDir: boolean): number {
  if (isDir) return name.length;
  const dot = name.lastIndexOf('.');
  return dot > 0 ? dot : name.length;
}

/** The folder holding a path: `/a/b.txt` and `/a/b/` give `/a/`. */
export function parentDir(path: string): string {
  const t = path.endsWith('/') ? path.slice(0, -1) : path;
  return t.slice(0, t.lastIndexOf('/') + 1) || '/';
}

/** Folders an upload of `rel` into `dir` touches: `dir` and every folder in `rel`. */
export function touchedDirs(dir: string, rel: string): string[] {
  const out = [dir];
  const parts = rel.split('/').slice(0, -1);
  let cur = dir;
  for (const p of parts) {
    cur += p + '/';
    out.push(cur);
  }
  return out;
}

const EXT: Record<string, EntryKind> = {};
const add = (kind: EntryKind, exts: string) => exts.split(' ').forEach((e) => (EXT[e] = kind));
add('image', 'jpg jpeg png gif webp avif bmp svg ico heic heif tif tiff');
add('video', 'mp4 m4v mov webm mkv avi ogv');
add('audio', 'mp3 m4a aac flac wav ogg oga opus');
add('pdf', 'pdf');
add('markdown', 'md markdown');
add('code', 'js ts tsx jsx rs py go c h cpp java rb sh css scss toml yaml yml xml');
add('text', 'txt log');
add('csv', 'csv tsv');
add('json', 'json');
add('font', 'ttf otf woff woff2');
add('archive', 'zip tar gz tgz bz2 xz 7z rar');
add('html', 'html htm');

/** A guess at an upload's kind from its extension, for the queue's icon. */
export function guessKind(name: string): EntryKind {
  const dot = name.lastIndexOf('.');
  return (dot >= 0 && EXT[name.slice(dot + 1).toLowerCase()]) || 'other';
}
