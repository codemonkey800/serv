import { flush } from 'solid-js';
import { afterEach, describe, expect, it } from 'vitest';
import { setPrefixForTest } from '../app/prefix';
import { syncRoute } from '../app/router';
import { currentNext, signInHref } from './signin';

const SIGN_IN = '/__serv?login';

function goto(url: string) {
  history.replaceState(null, '', url);
  syncRoute();
  flush();
}

afterEach(() => {
  setPrefixForTest(null);
  goto('/');
});

describe('signInHref', () => {
  it('appends the encoded next to the sign-in URL', () => {
    expect(signInHref(SIGN_IN, '/a/b.txt')).toBe('/__serv?login&next=%2Fa%2Fb.txt');
  });

  it('keeps the prefix that the server put in signIn', () => {
    expect(signInHref('/files/__serv?login', '/a')).toBe('/files/__serv?login&next=%2Fa');
  });
});

describe('currentNext', () => {
  it('is the path of a folder', () => {
    goto('/photos/');
    expect(currentNext()).toBe('/photos/');
    expect(signInHref(SIGN_IN, currentNext())).toBe('/__serv?login&next=%2Fphotos%2F');
  });

  it('keeps spaces encoded', () => {
    goto('/my%20docs/a%20b.txt');
    expect(currentNext()).toBe('/my%20docs/a%20b.txt');
    expect(signInHref(SIGN_IN, currentNext())).toBe('/__serv?login&next=%2Fmy%2520docs%2Fa%2520b.txt');
  });

  it('keeps ?view and the hash', () => {
    goto('/a.md?view#intro');
    expect(currentNext()).toBe('/a.md?view#intro');
    expect(signInHref(SIGN_IN, currentNext())).toBe('/__serv?login&next=%2Fa.md%3Fview%23intro');
  });

  it('keeps the entry of an archive', () => {
    goto('/a.zip?view&entry=dir%2Fx.txt');
    expect(currentNext()).toBe('/a.zip?view&entry=dir%2Fx.txt');
  });

  it('leaves the path prefix out', () => {
    setPrefixForTest('/files');
    goto('/files/my%20docs/a.txt?view');
    expect(currentNext()).toBe('/my%20docs/a.txt?view');
    expect(signInHref('/files/__serv?login', currentNext())).toBe(
      '/files/__serv?login&next=%2Fmy%2520docs%2Fa.txt%3Fview',
    );
  });

  it('is the root at the prefix itself', () => {
    setPrefixForTest('/files');
    goto('/files');
    expect(currentNext()).toBe('/');
  });
});
