// Builds the ready-to-run `curl` and `wget` commands the folder download menu copies.
// Pure: every input is an argument, except the path prefix, which comes from the page.

import { downloadUrl } from '../api/client';
import type { ArchiveFormat } from '../api/types';
import { prefix } from '../app/prefix';
import { browseUrl } from '../app/router';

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

/** The command for `kind` that downloads the folder at `opts.path`. It never holds a password. */
export function downloadCommand(kind: CommandKind, opts: CommandOptions): string {
  const path = opts.path.endsWith('/') ? opts.path : opts.path + '/';
  const name = outputName(path, opts.rootName);

  if (kind !== 'wget') {
    const { format, ext } = FORMAT[kind];
    const url = commandUrl(opts.origin + downloadUrl(path, format));
    const user = opts.auth ? ' -u USER' : '';
    return `curl -fL${user} -o ${shellQuote(name + ext)} ${shellQuote(url)}`;
  }

  const url = commandUrl(opts.origin + browseUrl(path) + '?raw' + (opts.hidden ? '&hidden=1' : ''));
  const cutDirs = segmentCount(prefix()) + segmentCount(path);
  const user = opts.auth ? ' --user=USER --ask-password' : '';
  return (
    `wget -r -l inf -np -nH --cut-dirs=${cutDirs} -e robots=off` +
    ` -R 'index.html?raw*' --accept-regex ${shellQuote(ACCEPT_REGEX)}${user}` +
    ` -P ${shellQuote(name)} ${shellQuote(url)}`
  );
}
