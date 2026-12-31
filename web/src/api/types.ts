// Shapes from docs/api.md.

export const ENTRY_KINDS = [
  'directory',
  'image',
  'video',
  'audio',
  'pdf',
  'markdown',
  'code',
  'text',
  'csv',
  'json',
  'font',
  'archive',
  'html',
  'other',
] as const;
export type EntryKind = (typeof ENTRY_KINDS)[number];

export interface Entry {
  name: string;
  path: string;
  kind: EntryKind;
  mime: string;
  size: number;
  mtime: number;
  isDir: boolean;
  isSymlink: boolean;
  /** Root-relative target of a symlink (leading `/`, trailing `/` for a folder). Omitted when unknown or withheld. */
  linkTarget?: string;
  hidden: boolean;
}

/** One entry a copy didn't make. `path` is root-relative with no trailing `/`, even for a folder. */
export interface CopyFailure {
  path: string;
  isDir: boolean;
  status: number;
  message: string;
}

/** What `fs/copy` answers, with 200 or, when `failed` or `stopped`, 207. */
export interface CopyResult {
  /** The new entry, under its final name. */
  entry: Entry;
  copied: { files: number; folders: number };
  failed: CopyFailure[];
  /** The copy ended early, so entries can be neither copied nor in `failed`. */
  stopped: boolean;
}

/** What the upload route does when the name is taken. */
export type OnConflict = 'fail' | 'overwrite' | 'rename';

/** One operation a caller can hold in a folder. The server lists them in this order. */
export type Op = 'read' | 'upload' | 'mkdir' | 'rename' | 'delete' | 'edit';

export interface Listing {
  path: string;
  /** The folder above, or `null` when the caller can't go up (the root, or the folder above is closed to them). */
  parent: string | null;
  /** The caller's operations in this folder. */
  can: Op[];
  writable: boolean;
  entries: Entry[];
}

export interface Info {
  version: string;
  rootName: string;
  /**
   * Set when several folders are served: `/` then only lists them, and takes no writes. Absent
   * otherwise.
   */
  multiRoot?: boolean;
  /** The share's label from `--title`. Absent when the flag isn't set. */
  title?: string;
  writable: boolean;
  /** The caller's operations at the served root. The UI gates on each Listing's own `can`. */
  can: Op[];
  auth: boolean;
  /** The signed-in user's name, `null` for an anonymous caller. */
  user: string | null;
  /** Where "Sign in" goes, with the path prefix and `?login`, ready for `&next=`. `null` when no user is defined. */
  signIn: string | null;
  tls: boolean;
  liveReload: boolean;
  thumbs: boolean;
  readme: boolean;
  ffmpeg: boolean;
  lanUrls: string[];
  maxUpload: number | null;
  /** The largest text file the editor opens or saves, in bytes: the smaller of 1 MiB and `--max-upload`. */
  maxEdit: number;
  /** Seconds a deleted item is kept in the trash, `null` when delete is permanent. */
  trashExpiry: number | null;
  /** Seconds the server keeps an unfinished upload (`--upload-expiry`). */
  uploadExpiry: number;
  /** The served file in single-file mode (path `/<name>`), `null` when serving a folder. */
  file: Entry | null;
}

export interface SearchResult {
  path: string;
  name: string;
  kind: EntryKind;
  isDir: boolean;
  score: number;
  indices: number[];
  /** Bytes; 0 for a folder or when unknown. */
  size: number;
  /** Epoch ms; 0 when unknown. */
  mtime: number;
}
export interface SearchResponse {
  results: SearchResult[];
  truncated: boolean;
  indexing: boolean;
  /** The query tokens the server took as filters, lowercased, in order. */
  filters: string[];
}

export interface SizeResponse {
  bytes: number;
  files: number;
  partial: boolean;
}

export interface MetaResponse {
  width?: number;
  height?: number;
  exif?: Record<string, string> | null;
  orientation?: number;
  video?: { codec: string; width: number; height: number; durationMs: number };
}

export interface SubtitleTrack {
  path: string;
  src: string;
  lang: string | null;
  label: string;
  format: 'vtt' | 'srt';
}
export interface SubtitlesResponse {
  tracks: SubtitleTrack[];
}

export interface ZipEntry {
  name: string;
  entry: string;
  isDir: boolean;
  size: number;
  compressedSize: number;
  mtime: number;
  kind: EntryKind;
}
export interface ZipListing {
  prefix: string;
  entries: ZipEntry[];
}

/** The archive formats of a folder download. */
export type ArchiveFormat = 'zip' | 'tar' | 'tar.gz';

export type ApiErrorCode =
  | 'bad_request'
  | 'unauthorized'
  | 'forbidden'
  | 'not_found'
  | 'conflict'
  | 'too_large'
  | 'unsupported'
  | 'write_disabled'
  | 'not_implemented'
  /** The request never got an HTTP response. */
  | 'network'
  /** The server answered with something that is not the documented error shape. */
  | 'unknown';
