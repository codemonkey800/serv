// The browser's own entry and folder actions. They only read, so they work without write mode.
import { downloadUrl } from '../api/client';
import { currentInfo } from '../api/info';
import type { ArchiveFormat, Entry } from '../api/types';
import { browseUrl, navigate, rawUrl, viewUrl } from '../app/router';
import { isMac } from '../lib/keys';
import { toast } from '../lib/toast';
import { openSave } from '../save';
import { canSave } from '../save/photos';
import { ARCHIVE_CHOICES, COMMAND_CHOICES, copyDownloadCommand, copyText, downloadHref } from '../share';
import { downloadCommand, fileCommand, type CommandKind } from '../share/command';
import { dropEditRequest, requestEdit } from '../viewers/edit/mode';
import { startDownload } from './download';
import {
  registerEntryActions,
  registerFolderActions,
  type EntryAction,
  type EntryContext,
  type FolderAction,
  type FolderContext,
} from './entry';
import { openEntryDialog, type EntryDialogRequest } from './EntryDialogs';
import { browserHandle } from './hooks';
import { showHidden } from './order';
import { selectAll } from './selection';

/** Where the app shows an entry: a folder's listing, or a file in the viewer. */
const pageOf = (e: Entry) => (e.isDir ? browseUrl(e.path) : viewUrl(e.path));

const openTab = (url: string) => void window.open(url, '_blank', 'noopener');

async function copy(text: string, done: string, failed: string) {
  if (await copyText(text)) toast(done);
  else toast(failed, { kind: 'error' });
}

const download = (url: string) => startDownload({ method: 'GET', url });

const downloadArchive = (folder: Entry, format?: string) =>
  download(downloadUrl(folder.path, format as ArchiveFormat | undefined));

const copyFolderCommand = (folder: Entry, kind?: string) =>
  copyDownloadCommand((i) =>
    downloadCommand((kind ?? 'curl-zip') as CommandKind, {
      origin: location.origin,
      path: folder.path,
      rootName: i?.rootName,
      auth: i?.auth ?? false,
      hidden: showHidden(),
    }),
  );

const copyFileCommand = (file: Entry) =>
  copyDownloadCommand((i) => fileCommand({ origin: location.origin, path: file.path, auth: i?.auth ?? false }));

/** True when the viewer of this file has an editor, and the caller may save from it. */
function editable({ entry, can }: EntryContext): boolean {
  const max = currentInfo()?.maxEdit;
  const kind = entry.kind === 'code' || entry.kind === 'text' || entry.kind === 'markdown';
  return kind && !entry.isDir && !entry.isSymlink && can.includes('edit') && max != null && entry.size <= max;
}

/** The actions that open a dialog about the entry. */
const dialog = (
  type: EntryDialogRequest['type'],
  label: string,
  icon: EntryAction['icon'],
): EntryAction => ({
  id: type,
  label,
  icon,
  group: 'get',
  run: (c) => openEntryDialog({ type, entry: c.entry }),
});

function entryActions(ctx: EntryContext): EntryAction[] {
  if (!ctx.can.includes('read')) return [];
  const { isDir } = ctx.entry;
  const out: EntryAction[] = [
    {
      id: 'open',
      label: 'Open',
      icon: isDir ? 'folder' : 'eye',
      group: 'open',
      // Enter and `o` are the cursor's own keys, so no `keys` here.
      kbd: '↵',
      run: (c) => navigate(pageOf(c.entry)),
    },
    { id: 'open-tab', label: 'Open in new tab', icon: 'ext', group: 'open', run: (c) => openTab(pageOf(c.entry)) },
  ];
  if (!isDir)
    out.push({
      id: 'open-raw',
      label: 'Open raw file',
      icon: 'file',
      group: 'open',
      run: (c) => openTab(rawUrl(c.entry.path)),
    });
  if (editable(ctx))
    out.push({
      id: 'edit',
      label: 'Edit',
      icon: 'pencil',
      group: 'open',
      run: (c) => {
        requestEdit(c.entry.path);
        // A move refused over unsaved changes must not open the editor on some later visit.
        if (!navigate(viewUrl(c.entry.path))) dropEditRequest();
      },
    });
  out.push(
    isDir
      ? {
          id: 'download-as',
          label: 'Download as…',
          icon: 'download',
          group: 'get',
          choices: ARCHIVE_CHOICES,
          run: (c, format) => downloadArchive(c.entry, format),
        }
      : {
          id: 'download',
          label: 'Download',
          icon: 'download',
          group: 'get',
          run: (c) => download(downloadHref(c.entry.path, true)),
        },
  );
  if (!isDir && canSave(ctx.entry.name))
    out.push({
      id: 'save-photos',
      label: 'Save to Photos',
      icon: 'savephoto',
      group: 'get',
      run: (c) =>
        openSave({
          items: [{ name: c.entry.name, url: rawUrl(c.entry.path), size: c.entry.size, mtime: c.entry.mtime }],
          download: () => download(downloadHref(c.entry.path, true)),
        }),
    });
  out.push(
    {
      id: 'copy-command',
      label: 'Copy download command',
      icon: 'terminal',
      group: 'get',
      ...(isDir
        ? { choices: COMMAND_CHOICES, run: (c: EntryContext, kind?: string) => void copyFolderCommand(c.entry, kind) }
        : { run: (c: EntryContext) => void copyFileCommand(c.entry) }),
    },
    {
      id: 'copy-link',
      label: 'Copy link',
      icon: 'link',
      group: 'get',
      run: (c) => void copy(location.origin + pageOf(c.entry), 'Link copied', 'Could not copy the link'),
    },
    {
      id: 'copy-path',
      label: 'Copy path',
      icon: 'clipboard',
      group: 'get',
      run: (c) => void copy(c.entry.path, 'Path copied', 'Could not copy the path'),
    },
    dialog('share', 'Share…', 'share'),
  );
  if (!isDir) out.push(dialog('checksum', 'Checksum', 'hash'));
  out.push(dialog('details', 'Details', 'info'));
  return out;
}

/** The browsed folder as an entry. Its listing doesn't say when it changed. */
function folderEntry(dir: string): Entry {
  const name = dir === '/' ? currentInfo()?.rootName || '/' : dir.slice(dir.lastIndexOf('/', dir.length - 2) + 1, -1);
  return {
    name,
    path: dir,
    kind: 'directory',
    mime: '',
    size: 0,
    mtime: 0,
    isDir: true,
    isSymlink: false,
    hidden: name.startsWith('.'),
  };
}

function folderActions(ctx: FolderContext): FolderAction[] {
  const out: FolderAction[] = [];
  if (ctx.can.includes('read'))
    out.push(
      {
        id: 'download-as',
        label: 'Download as…',
        icon: 'download',
        group: 'get',
        choices: ARCHIVE_CHOICES,
        run: (c, format) => downloadArchive(folderEntry(c.dir), format),
      },
      {
        id: 'copy-command',
        label: 'Copy download command',
        icon: 'terminal',
        group: 'get',
        choices: COMMAND_CHOICES,
        run: (c, kind) => void copyFolderCommand(folderEntry(c.dir), kind),
      },
      {
        id: 'copy-link',
        label: 'Copy link',
        icon: 'link',
        group: 'get',
        run: (c) => void copy(location.origin + browseUrl(c.dir), 'Link copied', 'Could not copy the link'),
      },
      {
        id: 'details',
        label: 'Details',
        icon: 'info',
        group: 'get',
        run: (c) => openEntryDialog({ type: 'details', entry: folderEntry(c.dir) }),
      },
    );
  out.push({ id: 'refresh', label: 'Refresh', icon: 'refresh', group: 'view', run: () => void browserHandle()?.refresh() });
  if (ctx.shown.length)
    out.push({
      id: 'select-all',
      label: 'Select all',
      icon: 'selectall',
      group: 'view',
      kbd: isMac() ? '⌘A' : 'Ctrl+A',
      run: (c) => selectAll(c.shown.map((e) => e.path)),
    });
  return out;
}

/** Registers them at order 0. Returns the unregister function. */
export function registerBrowserActions(): () => void {
  const offEntry = registerEntryActions(entryActions, 0);
  const offFolder = registerFolderActions(folderActions, 0);
  return () => {
    offEntry();
    offFolder();
  };
}
