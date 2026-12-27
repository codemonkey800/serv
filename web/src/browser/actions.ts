// The browser's own batch actions: download the selection as one archive, or copy the command that
// does. Both only read, so they work without write mode.
import { selectionDownload } from '../api/client';
import { currentInfo, info } from '../api/info';
import type { ArchiveFormat, Info } from '../api/types';
import { toast } from '../lib/toast';
import { selectionCommand, type CommandKind } from '../share/command';
import { copyText } from '../share';
import type { BatchAction, BatchChoice, BatchContext } from './batch';
import { startDownload } from './download';
import { showHidden } from './order';

// The same labels and hints as the header's folder download menu.
const FORMATS: (BatchChoice & { id: ArchiveFormat })[] = [
  { id: 'zip', label: 'Zip', hint: '.zip' },
  { id: 'tar', label: 'Tar', hint: '.tar' },
  { id: 'tar.gz', label: 'Gzipped tar', hint: '.tar.gz' },
];

const COMMANDS: (BatchChoice & { id: CommandKind })[] = [
  { id: 'curl-zip', label: 'curl', hint: '.zip' },
  { id: 'curl-tar', label: 'curl', hint: '.tar' },
  { id: 'curl-tar.gz', label: 'curl', hint: '.tar.gz' },
  { id: 'wget', label: 'wget', hint: 'recursive' },
];

async function copyCommand(ctx: BatchContext, kind: CommandKind) {
  const build = (i: Info | undefined) =>
    selectionCommand(kind, {
      origin: location.origin,
      path: ctx.dir,
      rootName: i?.rootName,
      auth: i?.auth ?? false,
      hidden: showHidden(),
      entries: ctx.entries.map((e) => ({ name: e.name, isDir: e.isDir })),
    });
  const loaded = currentInfo();
  let cmd: string;
  if (loaded) {
    // No await before the clipboard write, so it keeps the user gesture (Safari).
    cmd = build(loaded);
  } else {
    // Without info the command would miss the login prompt and the root's name.
    try {
      cmd = build(await info());
    } catch {
      toast('Could not copy the command', { kind: 'error' });
      return;
    }
  }
  if (await copyText(cmd)) toast('Command copied');
  else toast('Could not copy the command', { kind: 'error' });
}

export function browserActions(ctx: BatchContext): BatchAction[] {
  if (!ctx.can.includes('read')) return [];
  return [
    {
      id: 'download',
      label: 'Download',
      icon: 'download',
      choices: FORMATS,
      run: (c, format) => {
        const names = c.entries.map((e) => e.name);
        startDownload(selectionDownload(c.dir, names, format as ArchiveFormat | undefined));
      },
    },
    {
      id: 'copy-command',
      label: 'Copy command',
      icon: 'copy',
      choices: COMMANDS,
      run: (c, kind) => void copyCommand(c, (kind ?? 'curl-zip') as CommandKind),
    },
  ];
}
