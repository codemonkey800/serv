import type { Entry, EntryKind } from '../api/types';

// Mirrors src/kind.rs, for files the listing can't describe: zip entries' MIME type, and a file
// opened by URL whose folder listing is unavailable.
const BY_EXT: Record<string, EntryKind> = {};
const add = (kind: EntryKind, exts: string) => {
  for (const x of exts.split(' ')) BY_EXT[x] = kind;
};
add('image', 'png jpg jpeg gif webp avif bmp ico svg apng heic heif tif tiff');
add('video', 'mp4 m4v webm mov mkv ogv avi');
add('audio', 'mp3 m4a aac ogg oga opus wav flac weba');
add('pdf', 'pdf');
add('markdown', 'md markdown mdx');
add('csv', 'csv tsv');
add('json', 'json jsonc geojson');
add('font', 'ttf otf woff woff2');
add('archive', 'zip cbz jar');
add('html', 'html htm');
add('text', 'txt log srt vtt');
add(
  'code',
  'rs ts tsx js jsx mjs cjs py go java kt kts c h cc cpp hpp cs rb php swift sh bash zsh fish toml ' +
    'yaml yml xml css scss less sql lua dart ex exs hs ml r scala vue svelte ini conf env gradle',
);

const NAMED: Record<string, EntryKind> = {
  license: 'text',
  licence: 'text',
  readme: 'text',
  changelog: 'text',
  dockerfile: 'code',
  makefile: 'code',
};

export function extOf(name: string): string {
  const i = name.lastIndexOf('.');
  return i >= 0 ? name.slice(i + 1).toLowerCase() : '';
}

export function kindOf(name: string): EntryKind {
  const lower = name.toLowerCase();
  if (!lower.includes('.')) return NAMED[lower] ?? 'other';
  return BY_EXT[extOf(lower)] ?? 'other';
}

const MIME: Record<string, string> = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  avif: 'image/avif',
  bmp: 'image/bmp',
  ico: 'image/x-icon',
  svg: 'image/svg+xml',
  apng: 'image/apng',
  heic: 'image/heic',
  heif: 'image/heif',
  tif: 'image/tiff',
  tiff: 'image/tiff',
  mp4: 'video/mp4',
  m4v: 'video/x-m4v',
  webm: 'video/webm',
  mov: 'video/quicktime',
  mkv: 'video/x-matroska',
  ogv: 'video/ogg',
  avi: 'video/x-msvideo',
  mp3: 'audio/mpeg',
  m4a: 'audio/mp4',
  aac: 'audio/aac',
  ogg: 'audio/ogg',
  oga: 'audio/ogg',
  opus: 'audio/opus',
  wav: 'audio/wav',
  flac: 'audio/flac',
  weba: 'audio/webm',
  pdf: 'application/pdf',
  html: 'text/html',
  htm: 'text/html',
  json: 'application/json',
  txt: 'text/plain',
  md: 'text/markdown',
  csv: 'text/csv',
};

export function mimeOf(name: string): string {
  return MIME[extOf(name)] ?? 'application/octet-stream';
}

/** An Entry for a file known only by its path. */
export function synthEntry(path: string, name = path.slice(path.lastIndexOf('/') + 1)): Entry {
  return {
    name,
    path,
    kind: kindOf(name),
    mime: mimeOf(name),
    size: 0,
    mtime: 0,
    isDir: false,
    isSymlink: false,
    hidden: name.startsWith('.'),
  };
}
