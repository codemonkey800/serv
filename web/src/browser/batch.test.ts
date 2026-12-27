import { flush } from 'solid-js';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Op } from '../api/types';
import { batchActions, registerBatchActions, resetBatchActions, type BatchAction, type BatchContext } from './batch';

const ctx = (can: Op[] = ['read']): BatchContext => ({ dir: '/d/', entries: [], can });
const action = (id: string): BatchAction => ({ id, label: id, icon: 'check', run: vi.fn() });
const ids = (c = ctx()) => {
  flush();
  return batchActions(c).map((a) => a.id);
};

beforeEach(() => {
  resetBatchActions();
  flush();
});

describe('batch actions', () => {
  it('merges the providers by order, whenever they registered', () => {
    expect(ids()).toEqual([]);
    registerBatchActions(() => [action('move'), action('delete')], 10);
    registerBatchActions(() => [action('download')], 0);
    registerBatchActions(() => [action('last')], 20);
    expect(ids()).toEqual(['download', 'move', 'delete', 'last']);
  });

  it('drops a provider that unregisters, and only it', () => {
    const off = registerBatchActions(() => [action('a')], 0);
    registerBatchActions(() => [action('b')], 0);
    expect(ids()).toEqual(['a', 'b']);
    off();
    expect(ids()).toEqual(['b']);
  });

  it('leaves out what a provider leaves out for this context', () => {
    registerBatchActions((c) => (c.can.includes('delete') ? [action('delete')] : []), 0);
    expect(ids(ctx(['read']))).toEqual([]);
    expect(ids(ctx(['read', 'delete']))).toEqual(['delete']);
  });
});
