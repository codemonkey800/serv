// The browser's own batch actions: download the selection as one archive, save its photos and videos
// to Photos, or copy the command that downloads it. All only read, so they work without write mode.
import { selectionDownload } from '../api/client';
import type { ArchiveFormat } from '../api/types';
import { rawUrl } from '../app/router';
import { toast } from '../lib/toast';
import { openSave } from '../save';
import { pickSavable } from '../save/photos';
import { ARCHIVE_CHOICES, COMMAND_CHOICES, copyDownloadCommand } from '../share';
import { selectionCommand, type CommandKind } from '../share/command';
import type { BatchAction, BatchContext } from './batch';
import { startDownload } from './download';
import { showHidden } from './order';

const copyCommand = (ctx: BatchContext, kind: CommandKind) =>
  copyDownloadCommand((i) =>
    selectionCommand(kind, {
      origin: location.origin,
      path: ctx.dir,
      rootName: i?.rootName,
      auth: i?.auth ?? false,
      hidden: showHidden(),
      entries: ctx.entries.map((e) => ({ name: e.name, isDir: e.isDir })),
    }),
  );

/** Downloads the selection as one archive. */
function downloadSelection(c: BatchContext, format?: string) {
  const names = c.entries.map((e) => e.name);
  const req = selectionDownload(c.dir, names, format as ArchiveFormat | undefined);
  if (req) startDownload(req);
  else
    toast(
      "Can't download this selection: a name in it has a line break, and it is too long for a URL. " +
        'Select fewer entries, or use Copy command.',
      { kind: 'error' },
    );
}

/** Saves the photos and videos of the selection. The rest is left out, and the dialog says so. */
function saveSelection(c: BatchContext) {
  const { entries, skipped } = pickSavable(c.entries);
  openSave({
    items: entries.map((e) => ({ name: e.name, url: rawUrl(e.path), size: e.size, mtime: e.mtime })),
    skipped,
    download: () => downloadSelection(c),
  });
}

export function browserActions(ctx: BatchContext): BatchAction[] {
  if (!ctx.can.includes('read')) return [];
  const out: BatchAction[] = [
    { id: 'download', label: 'Download', icon: 'download', choices: ARCHIVE_CHOICES, run: downloadSelection },
  ];
  if (pickSavable(ctx.entries).entries.length > 0)
    out.push({ id: 'save-photos', label: 'Save to Photos', icon: 'savephoto', run: saveSelection });
  out.push(
    {
      id: 'copy-command',
      label: 'Copy command',
      icon: 'copy',
      choices: COMMAND_CHOICES,
      run: (c, kind) => void copyCommand(c, (kind ?? 'curl-zip') as CommandKind),
    },
  );
  return out;
}
