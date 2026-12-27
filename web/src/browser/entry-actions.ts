// The browser's own entry and folder actions. They only read, so they work without write mode.
import { browseUrl, navigate, viewUrl } from '../app/router';
import {
  registerEntryActions,
  registerFolderActions,
  type EntryAction,
  type EntryContext,
  type FolderAction,
  type FolderContext,
} from './entry';
import { browserHandle } from './hooks';
import { selectAll } from './selection';

const isMac = () => /Mac|iPhone|iPad/.test(navigator.platform);

function entryActions(ctx: EntryContext): EntryAction[] {
  if (!ctx.can.includes('read')) return [];
  return [
    {
      id: 'open',
      label: 'Open',
      icon: ctx.entry.isDir ? 'folder' : 'eye',
      group: 'open',
      // Enter and `o` are the cursor's own keys, so no `keys` here.
      kbd: '↵',
      run: (c) => navigate(c.entry.isDir ? browseUrl(c.entry.path) : viewUrl(c.entry.path)),
    },
  ];
}

function folderActions(ctx: FolderContext): FolderAction[] {
  const out: FolderAction[] = [
    { id: 'refresh', label: 'Refresh', icon: 'refresh', group: 'view', run: () => void browserHandle()?.refresh() },
  ];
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
