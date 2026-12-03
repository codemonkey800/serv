import { describe, expect, it } from 'vitest';
import { guessKind, keepBothName, nameError, parentDir, stemLength, touchedDirs } from './names';

describe('nameError', () => {
  it('accepts ordinary names, dotfiles and spaces', () => {
    expect(nameError('Day 2 – Belém')).toBeNull();
    expect(nameError('.env')).toBeNull();
    expect(nameError('a.tar.gz')).toBeNull();
  });

  it('rejects what the server rejects', () => {
    expect(nameError('')).toMatch(/Enter a name/);
    expect(nameError('   ')).toMatch(/Enter a name/);
    expect(nameError('.')).toMatch(/isn't a valid name/);
    expect(nameError('..')).toMatch(/isn't a valid name/);
    expect(nameError('a/b')).toMatch(/Slashes/);
    expect(nameError('a\\b')).toMatch(/Slashes/);
    expect(nameError('a\u0000b')).toMatch(/Control/);
    expect(nameError('x'.repeat(255))).toBeNull();
    expect(nameError('x'.repeat(256))).toMatch(/too long/);
    // 255 bytes, not characters: é is two bytes.
    expect(nameError('é'.repeat(128))).toMatch(/too long/);
  });

  it('flags a sibling with the same name', () => {
    expect(nameError('pics', ['pics', 'b'])).toBe('An item named “pics” already exists here.');
    expect(nameError('pics', ['pics'], 'folder')).toBe('A folder named “pics” already exists here.');
    expect(nameError('Pics', ['pics'])).toBeNull();
  });
});

describe('keepBothName', () => {
  it('numbers before the extension', () => {
    expect(keepBothName('photo.jpg', 1)).toBe('photo (1).jpg');
    expect(keepBothName('photo.jpg', 2)).toBe('photo (2).jpg');
    expect(keepBothName('a.tar.gz', 1)).toBe('a.tar (1).gz');
  });

  it('keeps folders in the relative name and handles dotfiles and no extension', () => {
    expect(keepBothName('trip/day 1/IMG.HEIC', 1)).toBe('trip/day 1/IMG (1).HEIC');
    expect(keepBothName('.env', 1)).toBe('.env (1)');
    expect(keepBothName('Makefile', 3)).toBe('Makefile (3)');
    expect(keepBothName('v1.2/notes', 1)).toBe('v1.2/notes (1)');
  });
});

describe('path helpers', () => {
  it('stemLength selects up to the extension for files only', () => {
    expect(stemLength('tram-28.mp4', false)).toBe(7);
    expect(stemLength('.env', false)).toBe(4);
    expect(stemLength('a.b', true)).toBe(3);
  });

  it('parentDir', () => {
    expect(parentDir('/a/b.txt')).toBe('/a/');
    expect(parentDir('/a/b/')).toBe('/a/');
    expect(parentDir('/a')).toBe('/');
  });

  it('touchedDirs lists every folder an upload creates or changes', () => {
    expect(touchedDirs('/d/', 'x.txt')).toEqual(['/d/']);
    expect(touchedDirs('/d/', 'trip/day 1/x.txt')).toEqual(['/d/', '/d/trip/', '/d/trip/day 1/']);
  });

  it('guessKind', () => {
    expect(guessKind('a.JPG')).toBe('image');
    expect(guessKind('a.flac')).toBe('audio');
    expect(guessKind('README')).toBe('other');
  });
});
