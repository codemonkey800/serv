// The browser's own batch actions: download the selection as one archive, or copy the command that
// does. Both only read, so they work without write mode.
import { selectionDownload } from '../api/client';
import type { ArchiveFormat } from '../api/types';
import { toast } from '../lib/toast';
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

export function browserActions(ctx: BatchContext): BatchAction[] {
  if (!ctx.can.includes('read')) return [];
  return [
    {
      id: 'download',
      label: 'Download',
      icon: 'download',
      choices: ARCHIVE_CHOICES,
      run: (c, format) => {
        const names = c.entries.map((e) => e.name);
        const req = selectionDownload(c.dir, names, format as ArchiveFormat | undefined);
        if (req) startDownload(req);
        else
          toast(
            "Can't download this selection: a name in it has a line break, and it is too long for a URL. " +
              'Select fewer entries, or use Copy command.',
            { kind: 'error' },
          );
      },
    },
    {
      id: 'copy-command',
      label: 'Copy command',
      icon: 'copy',
      choices: COMMAND_CHOICES,
      run: (c, kind) => void copyCommand(c, (kind ?? 'curl-zip') as CommandKind),
    },
  ];
}
