import { describe, expect, it } from 'vitest';
import solid from '@iconify-json/fa6-solid/icons.json';
import { FA_ALIASES } from './fa-aliases';
import faPack from './fa-pack';

describe('the Font Awesome alias map', () => {
  const has = (name: string) => Object.hasOwn(solid.icons, name);

  it('points every old name at an icon of the pack, and shadows none', () => {
    const entries = Object.entries(FA_ALIASES);
    expect(entries.length).toBeGreaterThan(0);
    expect(entries.filter(([, name]) => !has(name))).toEqual([]);
    expect(entries.filter(([old]) => has(old))).toEqual([]);
  });

  it.each([
    ['home', 'house'],
    ['cog', 'gear'],
    ['search', 'magnifying-glass'],
    ['times', 'xmark'],
    ['edit', 'pen-to-square'],
  ])('resolves the Font Awesome 5 name %s to %s', (old, name) => {
    expect(faPack.aliases?.[old]).toEqual({ parent: name });
  });

  it('adds each name with the fa- prefix, which shadows no icon', () => {
    expect(faPack.aliases?.['fa-user']).toEqual({ parent: 'user' });
    expect(faPack.aliases?.['fa-home']).toEqual({ parent: 'home' });
    expect(Object.keys(solid.icons).filter((name) => name.startsWith('fa-'))).toEqual([]);
  });
});
