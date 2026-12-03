import { zipList } from '../../api/client';
import type { ZipEntry } from '../../api/types';
import { rawUrl, viewUrl } from '../../app/router';
import { extOf } from '../../viewer/kind';

/** The folder prefix inside the archive: the router's `entry` param when it ends in `/`, else root. */
export function prefixOf(entryParam: string | null): string {
  return entryParam != null && entryParam.endsWith('/') ? entryParam : '';
}

export interface ArchiveCrumb {
  name: string;
  href: string;
  current: boolean;
}

/** The archive itself, then each folder of `prefix`, each linking to its `?view&entry=` URL. */
export function archiveCrumbs(archive: string, prefix: string): ArchiveCrumb[] {
  const segs = prefix.split('/').filter(Boolean);
  const out: ArchiveCrumb[] = [
    { name: archive.slice(archive.lastIndexOf('/') + 1), href: viewUrl(archive), current: segs.length === 0 },
  ];
  segs.forEach((name, i) => {
    out.push({
      name,
      href: viewUrl(archive, segs.slice(0, i + 1).join('/') + '/'),
      current: i === segs.length - 1,
    });
  });
  return out;
}

/**
 * Where clicking a row goes. A folder's `entry` is its prefix ending in `/`, so the listing moves
 * there; a file's `entry` is its exact name, which the frame opens with the matching viewer.
 */
export function entryHref(archive: string, z: ZipEntry): string {
  return viewUrl(archive, z.entry);
}

/** The archive download link: the raw file as an attachment. */
export function archiveDownloadUrl(archive: string): string {
  return rawUrl(archive) + '?download';
}

/** `ZIP`, `CBZ` or `JAR`, from the archive's extension. */
export function archiveType(name: string): string {
  return (extOf(name) || 'zip').toUpperCase();
}

export function isComic(name: string): boolean {
  return extOf(name) === 'cbz';
}

export interface Totals {
  files: number;
  folders: number;
  size: number;
  packed: number;
}

/** Counts and byte totals of one listing level. */
export function totals(entries: readonly ZipEntry[]): Totals {
  const t: Totals = { files: 0, folders: 0, size: 0, packed: 0 };
  for (const z of entries) {
    if (z.isDir) {
      t.folders++;
      continue;
    }
    t.files++;
    t.size += z.size || 0;
    t.packed += z.compressedSize || 0;
  }
  return t;
}

/** Most listings `firstImage` will fetch while looking for a page. */
export const COMIC_SEARCH_LIMIT = 64;

/**
 * The first image entry in listing order, searching folders depth-first from `prefix`. Comics
 * often keep their pages in a subfolder. Returns null when there is none within the limit.
 */
export async function firstImage(
  archive: string,
  prefix = '',
  list: (prefix: string) => Promise<ZipEntry[]> = async (p) => (await zipList(archive, p || undefined)).entries,
): Promise<ZipEntry | null> {
  let budget = COMIC_SEARCH_LIMIT;
  const walk = async (p: string): Promise<ZipEntry | null> => {
    if (budget-- <= 0) return null;
    const entries = await list(p);
    const img = entries.find((z) => !z.isDir && z.kind === 'image');
    if (img) return img;
    for (const z of entries) {
      if (!z.isDir) continue;
      const hit = await walk(z.entry);
      if (hit) return hit;
      if (budget <= 0) break;
    }
    return null;
  };
  return walk(prefix);
}
