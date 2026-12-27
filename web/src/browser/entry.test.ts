import { flush } from 'solid-js';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Op } from '../api/types';
import { registerBatchActions, resetBatchActions } from './batch';
import {
  actionKeys,
  entryActions,
  entryContext,
  folderActions,
  registerEntryActions,
  registerFolderActions,
  resetEntryActions,
  type EntryAction,
  type EntryContext,
  type EntryGroup,
  type FolderAction,
  type FolderGroup,
} from './entry';
import { entry } from './testutil';

const file = entry('/d/', 'a.txt');
const ctx = (can: Op[] = ['read']): EntryContext => ({ dir: '/d/', entry: file, can, where: 'browser' });
const action = (id: string, group: EntryGroup = 'open'): EntryAction => ({
  id,
  label: id,
  icon: 'check',
  group,
  run: vi.fn(),
});
const folderAction = (id: string, group: FolderGroup): FolderAction => ({
  id,
  label: id,
  icon: 'check',
  group,
  run: vi.fn(),
});
const ids = (c = ctx()) => {
  flush();
  return entryActions(c).map((a) => a.id);
};

beforeEach(() => {
  resetEntryActions();
  resetBatchActions();
  flush();
});

describe('entry actions', () => {
  it('merges the providers by order, whenever they registered', () => {
    expect(ids()).toEqual([]);
    registerEntryActions(() => [action('second'), action('third')], 10);
    registerEntryActions(() => [action('first')], 0);
    expect(ids()).toEqual(['first', 'second', 'third']);
  });

  it('sorts by group, keeping the provider order within one', () => {
    registerEntryActions(() => [action('open'), action('rename', 'change'), action('delete', 'delete')], 0);
    registerEntryActions(() => [action('copy', 'get'), action('move', 'change'), action('tab')], 1);
    expect(ids()).toEqual(['open', 'tab', 'copy', 'rename', 'move', 'delete']);
  });

  it('drops a provider that unregisters, and only it', () => {
    const off = registerEntryActions(() => [action('a')], 0);
    registerEntryActions(() => [action('b')], 0);
    expect(ids()).toEqual(['a', 'b']);
    off();
    expect(ids()).toEqual(['b']);
  });

  it('leaves out what a provider leaves out for this context', () => {
    registerEntryActions((c) => (c.can.includes('delete') ? [action('delete', 'delete')] : []), 0);
    expect(ids(ctx(['read']))).toEqual([]);
    expect(ids(ctx(['read', 'delete']))).toEqual(['delete']);
  });

  it('keeps the folder actions apart, in their own group order', () => {
    registerEntryActions(() => [action('open')], 0);
    registerFolderActions(() => [folderAction('refresh', 'view')], 0);
    registerFolderActions(() => [folderAction('mkdir', 'new'), folderAction('link', 'get')], 1);
    flush();
    expect(folderActions({ dir: '/d/', can: ['read'], shown: [] }).map((a) => a.id)).toEqual(['mkdir', 'link', 'refresh']);
    expect(ids()).toEqual(['open']);
  });
});

describe('action keys', () => {
  const keys = () => {
    flush();
    return actionKeys().sort();
  };

  it('holds what batch, entry and folder registrations declared, each once', () => {
    expect(keys()).toEqual([]);
    const batch = registerBatchActions(() => [], 1, ['shift+m', 'Delete']);
    const one = registerEntryActions(() => [], 1, ['F2', 'Delete']);
    registerFolderActions(() => [], 1, ['shift+n']);
    expect(keys()).toEqual(['Delete', 'F2', 'shift+m', 'shift+n']);
    batch();
    expect(keys()).toEqual(['Delete', 'F2', 'shift+n']);
    one();
    expect(keys()).toEqual(['shift+n']);
  });
});

describe('the context of an entry', () => {
  const browsed = { dir: '/d/', can: ['read', 'delete'] as Op[] };

  it("takes the folder's operations for an entry in the browsed folder", () => {
    expect(entryContext(browsed, file, 'browser')).toEqual({ ...ctx(['read', 'delete']), dir: '/d/' });
    expect(entryContext(browsed, entry('/d/', 'sub', 'directory'), 'search').can).toEqual(['read', 'delete']);
  });

  it('knows only read for an entry elsewhere', () => {
    const below = entryContext(browsed, entry('/d/sub/', 'x.txt'), 'search');
    expect([below.dir, below.can]).toEqual(['/d/sub/', ['read']]);
    expect(entryContext(browsed, entry('/', 'd', 'directory'), 'search')).toMatchObject({ dir: '/', can: ['read'] });
  });
});
