import { afterEach, describe, expect, it } from 'vitest';
import { setPrefixForTest } from '../app/prefix';
import {
  DEFAULT_EXPIRY_MS,
  localUploadStore,
  STORE_PREFIX,
  type UploadIdentity,
  uploadKey,
} from './upload-store';

const TOKEN = '0123456789abcdef0123456789abcdef';
const OTHER = 'fedcba9876543210fedcba9876543210';
const NOW = 1_700_000_000_000;
const MAX = DEFAULT_EXPIRY_MS;

const identity: UploadIdentity = { user: null, dir: '/docs/', name: 'a.bin', size: 1000, lastModified: 5000 };
const keyOf = (over: Partial<UploadIdentity> = {}) => uploadKey({ ...identity, ...over })!;
const entry = (at: unknown, token: unknown = TOKEN) => JSON.stringify({ token, at });

afterEach(() => {
  localStorage.clear();
  setPrefixForTest('');
});

describe('uploadKey', () => {
  it('is equal for equal identities', () => {
    expect(uploadKey({ ...identity })).toBe(uploadKey({ ...identity }));
    expect(uploadKey(identity)!.startsWith(STORE_PREFIX)).toBe(true);
  });

  it('differs when any part differs', () => {
    const keys = [
      keyOf(),
      keyOf({ user: 'ann' }),
      keyOf({ user: 'bob' }),
      keyOf({ dir: '/other/' }),
      keyOf({ name: 'b.bin' }),
      keyOf({ size: 1001 }),
      keyOf({ lastModified: 5001 }),
    ];
    setPrefixForTest('/files');
    keys.push(keyOf());
    expect(new Set(keys).size).toBe(keys.length);
  });

  it('is null for a file that is not remembered', () => {
    expect(uploadKey({ ...identity, size: 0 })).toBeNull();
    expect(uploadKey({ ...identity, size: NaN })).toBeNull();
    expect(uploadKey({ ...identity, lastModified: NaN })).toBeNull();
  });
});

describe('localUploadStore', () => {
  const store = localUploadStore();

  it('loads what it saved', () => {
    expect(store.load(keyOf(), MAX, NOW)).toBeNull();
    expect(store.save(keyOf(), TOKEN, NOW)).toBe(true);
    expect(store.load(keyOf(), MAX, NOW + 1)).toEqual({ token: TOKEN, at: NOW });
  });

  it.each([
    ['not JSON', 'nope'],
    ['a JSON string', JSON.stringify(TOKEN)],
    ['a JSON array', JSON.stringify([TOKEN, NOW])],
    ['JSON null', 'null'],
    ['a missing token', JSON.stringify({ at: NOW })],
    ['a 5-character token', entry(NOW, 'abcde')],
    ['a token with a space', entry(NOW, '0123456789 abcdef')],
    ['at as a string', entry(String(NOW))],
    ['an age equal to the limit', entry(NOW - MAX)],
    ['a time too far in the future', entry(NOW + MAX + 1)],
  ])('removes %s on load', (_, value) => {
    localStorage.setItem(keyOf(), value);
    expect(store.load(keyOf(), MAX, NOW)).toBeNull();
    expect(localStorage.getItem(keyOf())).toBeNull();
  });

  it('keeps an entry saved slightly in the future', () => {
    store.save(keyOf(), TOKEN, NOW + 1000);
    expect(store.load(keyOf(), MAX, NOW)).toEqual({ token: TOKEN, at: NOW + 1000 });
  });

  it('removes only its own token', () => {
    store.save(keyOf(), TOKEN, NOW);
    store.remove(keyOf(), OTHER);
    expect(store.load(keyOf(), MAX, NOW)).not.toBeNull();
    store.remove(keyOf(), TOKEN);
    expect(localStorage.getItem(keyOf())).toBeNull();

    localStorage.setItem(keyOf(), 'nope');
    store.remove(keyOf(), TOKEN);
    expect(localStorage.getItem(keyOf())).toBeNull();
  });

  it('prunes the expired and malformed entries of this path prefix', () => {
    setPrefixForTest('/other');
    const elsewhere = keyOf();
    localStorage.setItem(elsewhere, entry(NOW - MAX));
    setPrefixForTest('');

    const fresh = keyOf({ name: 'fresh' });
    localStorage.setItem(fresh, entry(NOW - 1));
    localStorage.setItem(keyOf({ name: 'old' }), entry(NOW - MAX));
    localStorage.setItem(keyOf({ name: 'future' }), entry(NOW + MAX));
    localStorage.setItem(keyOf({ name: 'bad' }), 'nope');
    localStorage.setItem(`${STORE_PREFIX}not an array`, entry(NOW));
    localStorage.setItem('serv:theme', 'dark');

    expect(store.prune(MAX, NOW)).toBe(4);
    expect(Object.keys(localStorage).sort()).toEqual([elsewhere, fresh, 'serv:theme'].sort());
    expect(store.prune(MAX, NOW)).toBe(0);
  });
});

describe('storage that fails', () => {
  function refuse(): never {
    throw new Error('blocked');
  }
  const broken: Storage = {
    length: 1,
    clear: refuse,
    getItem: refuse,
    setItem: refuse,
    removeItem: refuse,
    key: refuse,
  };

  const cases: [string, () => Storage | undefined][] = [
    ['methods that throw', () => broken],
    ['a getter that throws', refuse],
    ['no storage', () => undefined],
  ];

  it.each(cases)('changes nothing with %s', (_, storage) => {
    const store = localUploadStore(storage);
    expect(store.load(keyOf(), MAX, NOW)).toBeNull();
    expect(store.save(keyOf(), TOKEN, NOW)).toBe(false);
    expect(() => store.remove(keyOf(), TOKEN)).not.toThrow();
    expect(store.prune(MAX, NOW)).toBe(0);
  });
});
