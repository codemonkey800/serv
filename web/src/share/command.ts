// Builds the ready-to-run `curl` and `wget` commands that the folder download menu, the selection
// bar and an entry's menu copy.
// Pure: every input is an argument, except the path prefix, which comes from the page.

import { downloadUrl, encodePath, servUrl } from '../api/client';
import type { ArchiveFormat } from '../api/types';
import { prefix } from '../app/prefix';
import { browseUrl, rawUrl } from '../app/router';

export type CommandKind = 'curl-zip' | 'curl-tar' | 'curl-tar.gz' | 'wget';

export interface CommandOptions {
  /** `location.origin`, e.g. `http://192.168.1.24:8080`. */
  origin: string;
  /** The folder, root-relative (`/photos/2024/`). A missing trailing slash is added. */
  path: string;
  /** The served root's name, used as the output name for `/`. */
  rootName?: string;
  /** True when the server has logins: the command then prompts for a password. */
  auth: boolean;
  /** Mirror hidden files too (wget only). */
  hidden: boolean;
}

/**
 * Wraps `s` in single quotes, writing each `'` as `'\''`. Safe in sh, bash and zsh for any `s`.
 * fish also reads `\\` and `\'` inside single quotes as escapes, so callers must not pass a
 * backslash: `outputName` replaces it and URLs encode it as `%5C`.
 */
export function shellQuote(s: string): string {
  return `'${s.replace(/'/g, `'\\''`)}'`;
}

/**
 * The name the download is saved under: the folder's last path segment, or `rootName` for
 * `/`. Control characters, `/` and `\` become `_`; an empty name, `.` or `..` becomes
 * `download`.
 */
export function outputName(path: string, rootName: string | undefined): string {
  const segments = path.split('/').filter(Boolean);
  const raw = segments.length ? segments[segments.length - 1] : (rootName ?? '');
  const name = raw.replace(/[\u0000-\u001f\u007f-\u009f/\\]/g, '_');
  return name === '' || name === '.' || name === '..' ? 'download' : name;
}

const segmentCount = (p: string) => p.split('/').filter(Boolean).length;

/** A URL for a command: `'` would end the shell quote, so it is written as `%27`. */
const commandUrl = (u: string) => u.replace(/'/g, '%27');

const FORMAT: Record<Exclude<CommandKind, 'wget'>, { format: ArchiveFormat; ext: string }> = {
  'curl-zip': { format: 'zip', ext: '.zip' },
  'curl-tar': { format: 'tar', ext: '.tar' },
  'curl-tar.gz': { format: 'tar.gz', ext: '.tar.gz' },
};

/**
 * Which URLs wget may fetch: a name that does not end in `/` and has no query (files, however
 * they are linked), or a folder's own `?raw` listing. Query-string links to files, such as
 * `style.css?v=2`, would save under that name. `[?]` rather than `\?` keeps the command free of
 * backslashes.
 */
const ACCEPT_REGEX = '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$';

const slashed = (p: string) => (p.endsWith('/') ? p : p + '/');

const curlUser = (auth: boolean) => (auth ? ' -u USER' : '');

const wgetUser = (auth: boolean) => (auth ? ' --user=USER --ask-password' : '');

/** A folder's `?raw` listing, which is what wget walks. */
const rawListingUrl = (path: string, opts: CommandOptions) =>
  commandUrl(opts.origin + browseUrl(path) + '?raw' + (opts.hidden ? '&hidden=1' : ''));

/** wget mirroring `urls`, all of them inside the folder `path`, into a folder named after it. */
function wgetCommand(path: string, urls: string[], opts: CommandOptions): string {
  const cutDirs = segmentCount(prefix()) + segmentCount(path);
  return (
    `wget -r -l inf -np -nH --cut-dirs=${cutDirs} -e robots=off` +
    ` -R 'index.html?raw*' --accept-regex ${shellQuote(ACCEPT_REGEX)}${wgetUser(opts.auth)}` +
    ` -P ${shellQuote(outputName(path, opts.rootName))} ${urls.map(shellQuote).join(' ')}`
  );
}

/**
 * wget fetching `urls`, files of the folder `path`, into a folder named after it. Not recursive,
 * so the links in an HTML or CSS file among them aren't followed. `-N` makes a second run replace
 * a file rather than save it beside the first, as the mirror does.
 */
function wgetFilesCommand(path: string, urls: string[], opts: CommandOptions): string {
  const dir = shellQuote(outputName(path, opts.rootName));
  return `wget -N${wgetUser(opts.auth)} -P ${dir} ${urls.map(shellQuote).join(' ')}`;
}

/** The command for `kind` that downloads the folder at `opts.path`. It never holds a password. */
export function downloadCommand(kind: CommandKind, opts: CommandOptions): string {
  const path = slashed(opts.path);
  if (kind === 'wget') return wgetCommand(path, [rawListingUrl(path, opts)], opts);
  const { format, ext } = FORMAT[kind];
  const url = commandUrl(opts.origin + downloadUrl(path, format));
  const name = outputName(path, opts.rootName) + ext;
  return `curl -fL${curlUser(opts.auth)} -o ${shellQuote(name)} ${shellQuote(url)}`;
}

/** One `curl` line that saves the file at `path` under its own name. It never holds a password. */
export function fileCommand(opts: { origin: string; path: string; auth: boolean }): string {
  const url = commandUrl(opts.origin + rawUrl(opts.path));
  return `curl -fL${curlUser(opts.auth)} -o ${shellQuote(outputName(opts.path, undefined))} ${shellQuote(url)}`;
}

/** The longest `-d` argument to write. Linux refuses one of 128 KiB or more. */
const MAX_DATA_ARG = 64 * 1024;

/** `params` joined by `&` into strings of at most `max` characters, never splitting one. */
function joinWithin(params: readonly string[], max: number): string[] {
  const out: string[] = [];
  for (const p of params) {
    const last = out.length - 1;
    if (last >= 0 && out[last].length + 1 + p.length <= max) out[last] += '&' + p;
    else out.push(p);
  }
  return out;
}

export interface SelectionCommandOptions extends CommandOptions {
  /** Entries of the folder at `path`. */
  entries: { name: string; isDir: boolean }[];
}

/**
 * The command for `kind` that downloads `opts.entries` of the folder at `opts.path`. curl posts the
 * names, over as many `-d` options as keep each argument small (curl joins them with `&`). wget has
 * no archive to ask for, so it fetches the files and mirrors the folders, in two commands when there
 * are both. The system still limits the length of a whole command (about 2 MiB on Linux, 1 MiB on
 * macOS), so a very large selection doesn't run.
 */
export function selectionCommand(kind: CommandKind, opts: SelectionCommandOptions): string {
  const path = slashed(opts.path);
  if (kind === 'wget') {
    const files = opts.entries.filter((e) => !e.isDir).map((e) => commandUrl(opts.origin + rawUrl(path + e.name)));
    const folders = opts.entries.filter((e) => e.isDir).map((e) => rawListingUrl(path + e.name + '/', opts));
    return [
      ...(files.length ? [wgetFilesCommand(path, files, opts)] : []),
      ...(folders.length ? [wgetCommand(path, folders, opts)] : []),
    ].join(' ; ');
  }
  const { format, ext } = FORMAT[kind];
  // Encoded here, so the body holds no quote or backslash for a shell to read.
  const params = [
    `path=${encodePath(path)}`,
    ...(format === 'zip' ? [] : [`format=${format}`]),
    ...opts.entries.map((e) => `name=${encodeURIComponent(e.name)}`),
  ].map(commandUrl);
  const data = joinWithin(params, MAX_DATA_ARG)
    .map((body) => `-d ${shellQuote(body)}`)
    .join(' ');
  const name = outputName(path, opts.rootName) + ext;
  const url = commandUrl(opts.origin + servUrl('/download'));
  return `curl -fL${curlUser(opts.auth)} -o ${shellQuote(name)} ${data} ${shellQuote(url)}`;
}
