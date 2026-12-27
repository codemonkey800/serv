import { afterEach, describe, expect, it } from 'vitest';
import { setPrefixForTest } from '../app/prefix';
import {
  downloadCommand,
  fileCommand,
  outputName,
  selectionCommand,
  shellQuote,
  type CommandOptions,
  type SelectionCommandOptions,
} from './command';

afterEach(() => setPrefixForTest(null));

const plain: CommandOptions = {
  origin: 'http://192.168.1.24:8080',
  path: '/photos/2024/',
  auth: false,
  hidden: false,
};

describe('shellQuote', () => {
  it.each([
    ['plain', `'plain'`],
    ['a b', `'a b'`],
    [`it's`, `'it'\\''s'`],
    ['a&b', `'a&b'`],
    ['$HOME', `'$HOME'`],
    ['`id`', "'`id`'"],
    ['say "hi"', `'say "hi"'`],
    ['wow!', `'wow!'`],
    ['-rf', `'-rf'`],
    ['', `''`],
    [`''`, `''\\'''\\'''`],
  ])('quotes %j', (input, expected) => {
    expect(shellQuote(input)).toBe(expected);
  });
});

describe('outputName', () => {
  it('uses the last path segment', () => {
    expect(outputName('/photos/2024/', 'media')).toBe('2024');
    expect(outputName('/photos/2024', 'media')).toBe('2024');
  });

  it('uses the root name for the root', () => {
    expect(outputName('/', 'media')).toBe('media');
  });

  it('falls back to download when the root has no name', () => {
    expect(outputName('/', undefined)).toBe('download');
    expect(outputName('/', '')).toBe('download');
  });

  it('turns a root name of / into _', () => {
    expect(outputName('/', '/')).toBe('_');
  });

  it('replaces control characters, slashes and backslashes', () => {
    expect(outputName('/a\tb\nc\u001b[31md\u007fe/', undefined)).toBe('a_b_c_[31md_e');
    expect(outputName('/a\\b/', undefined)).toBe('a_b');
    expect(outputName('/', 'x/y\\z')).toBe('x_y_z');
  });

  it('guards . and ..', () => {
    expect(outputName('/..', undefined)).toBe('download');
    expect(outputName('/a/../', undefined)).toBe('download');
    expect(outputName('/.', undefined)).toBe('download');
    expect(outputName('/', '..')).toBe('download');
    expect(outputName('/', '.')).toBe('download');
  });

  it('keeps a leading dash and unicode', () => {
    expect(outputName('/-rf/', undefined)).toBe('-rf');
    expect(outputName('/café/', undefined)).toBe('café');
  });
});

describe('downloadCommand: exact output', () => {
  it('builds the plain commands', () => {
    expect(downloadCommand('curl-zip', plain)).toBe(
      `curl -fL -o '2024.zip' 'http://192.168.1.24:8080/__serv/download?path=/photos/2024/'`,
    );
    expect(downloadCommand('curl-tar', plain)).toBe(
      `curl -fL -o '2024.tar' 'http://192.168.1.24:8080/__serv/download?path=/photos/2024/&format=tar'`,
    );
    expect(downloadCommand('curl-tar.gz', plain)).toBe(
      `curl -fL -o '2024.tar.gz' 'http://192.168.1.24:8080/__serv/download?path=/photos/2024/&format=tar.gz'`,
    );
    expect(downloadCommand('wget', plain)).toBe(
      `wget -r -l inf -np -nH --cut-dirs=2 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P '2024' 'http://192.168.1.24:8080/photos/2024/?raw'`,
    );
  });

  it('builds the prefixed commands with a quote, logins and hidden files', () => {
    setPrefixForTest('/files');
    const opts: CommandOptions = {
      origin: 'https://example.com',
      path: `/it's (1) & co!/`,
      auth: true,
      hidden: true,
    };
    expect(downloadCommand('curl-zip', opts)).toBe(
      `curl -fL -u USER -o 'it'\\''s (1) & co!.zip' 'https://example.com/files/__serv/download?path=/it%27s%20(1)%20%26%20co!/'`,
    );
    expect(downloadCommand('wget', opts)).toBe(
      `wget -r -l inf -np -nH --cut-dirs=2 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' --user=USER --ask-password -P 'it'\\''s (1) & co!' 'https://example.com/files/it%27s%20(1)%20%26%20co!/?raw&hidden=1'`,
    );
  });

  it('builds the root commands', () => {
    setPrefixForTest('/files');
    const opts: CommandOptions = {
      origin: 'https://example.com',
      path: '/',
      rootName: 'media',
      auth: false,
      hidden: false,
    };
    expect(downloadCommand('curl-zip', opts)).toBe(
      `curl -fL -o 'media.zip' 'https://example.com/files/__serv/download?path=/'`,
    );
    expect(downloadCommand('wget', opts)).toBe(
      `wget -r -l inf -np -nH --cut-dirs=1 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P 'media' 'https://example.com/files/?raw'`,
    );
  });

  it('counts no directories for an unprefixed root', () => {
    expect(downloadCommand('wget', { ...plain, path: '/', rootName: 'r' })).toBe(
      `wget -r -l inf -np -nH --cut-dirs=0 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P 'r' 'http://192.168.1.24:8080/?raw'`,
    );
  });
});

describe('downloadCommand: quoting', () => {
  it.each([
    [`it's`, `'it'\\''s.zip'`],
    ['a b', `'a b.zip'`],
    ['a&b', `'a&b.zip'`],
    ['$HOME', `'$HOME.zip'`],
    ['`id`', "'`id`.zip'"],
    ['say "hi"', `'say "hi".zip'`],
    ['wow!', `'wow!.zip'`],
    ['-rf', `'-rf.zip'`],
  ])('quotes the output name %j', (dir, quoted) => {
    expect(downloadCommand('curl-zip', { ...plain, path: `/${dir}/` })).toMatch(
      new RegExp(`^curl -fL -o ${quoted.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} '`),
    );
  });

  it('quotes the wget output folder', () => {
    expect(downloadCommand('wget', { ...plain, path: '/$HOME/' })).toContain(` -P '$HOME' `);
    expect(downloadCommand('wget', { ...plain, path: '/-x/' })).toContain(` -P '-x' `);
  });
});

describe('downloadCommand: URL encoding', () => {
  const urlOf = (kind: 'curl-zip' | 'wget', path: string) =>
    downloadCommand(kind, { ...plain, path }).match(/'(http[^']*)'$/)![1];

  it('encodes each segment', () => {
    expect(urlOf('wget', '/a b/c/')).toBe('http://192.168.1.24:8080/a%20b/c/?raw');
    expect(urlOf('wget', '/100%/')).toBe('http://192.168.1.24:8080/100%25/?raw');
    expect(urlOf('wget', '/a#b/')).toBe('http://192.168.1.24:8080/a%23b/?raw');
    expect(urlOf('wget', '/a?b/')).toBe('http://192.168.1.24:8080/a%3Fb/?raw');
    expect(urlOf('wget', '/a&b/')).toBe('http://192.168.1.24:8080/a%26b/?raw');
    expect(urlOf('wget', '/café/')).toBe('http://192.168.1.24:8080/caf%C3%A9/?raw');
    expect(urlOf('curl-zip', '/a b/c/')).toBe(
      'http://192.168.1.24:8080/__serv/download?path=/a%20b/c/',
    );
    expect(urlOf('curl-zip', '/100%/#/')).toBe(
      'http://192.168.1.24:8080/__serv/download?path=/100%25/%23/',
    );
  });

  it('writes a single quote as %27, never raw', () => {
    expect(urlOf('wget', `/it's/`)).toBe('http://192.168.1.24:8080/it%27s/?raw');
    expect(urlOf('curl-zip', `/it's/`)).toBe('http://192.168.1.24:8080/__serv/download?path=/it%27s/');
  });
});

describe('downloadCommand: prefix', () => {
  it('puts the prefix in the URL and counts it in --cut-dirs', () => {
    setPrefixForTest('/files');
    expect(downloadCommand('curl-tar', plain)).toBe(
      `curl -fL -o '2024.tar' 'http://192.168.1.24:8080/files/__serv/download?path=/photos/2024/&format=tar'`,
    );
    expect(downloadCommand('wget', plain)).toBe(
      `wget -r -l inf -np -nH --cut-dirs=3 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P '2024' 'http://192.168.1.24:8080/files/photos/2024/?raw'`,
    );
  });

  it('handles a multi-segment prefix', () => {
    setPrefixForTest('/a/b');
    expect(downloadCommand('curl-zip', plain)).toBe(
      `curl -fL -o '2024.zip' 'http://192.168.1.24:8080/a/b/__serv/download?path=/photos/2024/'`,
    );
    expect(downloadCommand('wget', plain)).toBe(
      `wget -r -l inf -np -nH --cut-dirs=4 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P '2024' 'http://192.168.1.24:8080/a/b/photos/2024/?raw'`,
    );
  });
});

describe('downloadCommand: logins', () => {
  const kinds = ['curl-zip', 'curl-tar', 'curl-tar.gz', 'wget'] as const;

  it('adds the USER placeholder only with auth', () => {
    for (const kind of kinds) {
      expect(downloadCommand(kind, plain)).not.toContain('USER');
    }
    expect(downloadCommand('curl-zip', { ...plain, auth: true })).toContain(' -u USER ');
    expect(downloadCommand('curl-tar', { ...plain, auth: true })).toContain(' -u USER ');
    expect(downloadCommand('curl-tar.gz', { ...plain, auth: true })).toContain(' -u USER ');
    expect(downloadCommand('wget', { ...plain, auth: true })).toContain(
      " --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' --user=USER --ask-password -P ",
    );
  });

  it('never has a password or userinfo', () => {
    for (const kind of kinds) {
      const cmd = downloadCommand(kind, { ...plain, origin: 'http://h', auth: true });
      expect(cmd).not.toMatch(/USER:/);
      expect(cmd).not.toContain('@');
      expect(cmd).toContain("'http://h/");
    }
  });
});

describe('downloadCommand: hidden files', () => {
  it('adds hidden=1 to wget only', () => {
    expect(downloadCommand('wget', { ...plain, hidden: true })).toBe(
      `wget -r -l inf -np -nH --cut-dirs=2 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P '2024' 'http://192.168.1.24:8080/photos/2024/?raw&hidden=1'`,
    );
    for (const kind of ['curl-zip', 'curl-tar', 'curl-tar.gz'] as const) {
      expect(downloadCommand(kind, { ...plain, hidden: true })).toBe(downloadCommand(kind, plain));
      expect(downloadCommand(kind, { ...plain, hidden: true })).not.toContain('hidden');
    }
  });
});

describe('downloadCommand: path normalising', () => {
  it('gives the same command with and without a trailing slash', () => {
    for (const kind of ['curl-zip', 'curl-tar', 'curl-tar.gz', 'wget'] as const) {
      expect(downloadCommand(kind, { ...plain, path: '/photos/2024' })).toBe(
        downloadCommand(kind, plain),
      );
    }
  });
});

describe('downloadCommand: backslashes', () => {
  it('never holds a backslash, which fish reads as an escape inside single quotes', () => {
    setPrefixForTest('/fi\\les');
    for (const kind of ['curl-zip', 'curl-tar', 'curl-tar.gz', 'wget'] as const) {
      for (const hidden of [false, true]) {
        const cmd = downloadCommand(kind, {
          ...plain,
          path: '/a\\b/c\\/',
          rootName: 'r\\oot',
          hidden,
        });
        expect(cmd).not.toContain('\\');
      }
    }
    expect(downloadCommand('wget', { ...plain, path: '/', rootName: 'a\\b' })).toContain(`-P 'a_b'`);
  });
});

describe('selectionCommand', () => {
  const URL = 'http://192.168.1.24:8080/__serv/download';
  const file = (name: string) => ({ name, isDir: false });
  const picked: SelectionCommandOptions = {
    ...plain,
    entries: [file('a.jpg'), { name: '2025', isDir: true }],
  };

  it.each([
    ['curl-zip', '2024.zip', ''],
    ['curl-tar', '2024.tar', '&format=tar'],
    ['curl-tar.gz', '2024.tar.gz', '&format=tar.gz'],
  ] as const)('posts the names with %s', (kind, out, format) => {
    const body = `path=/photos/2024/${format}&name=a.jpg&name=2025`;
    expect(selectionCommand(kind, picked)).toBe(`curl -fL -o '${out}' -d '${body}' '${URL}'`);
    expect(selectionCommand(kind, { ...picked, auth: true })).toBe(
      `curl -fL -u USER -o '${out}' -d '${body}' '${URL}'`,
    );
  });

  // Linux refuses one argument of 128 KiB or more with "Argument list too long".
  it('splits a long body over several -d options, each well under the argument cap', () => {
    const names = Array.from({ length: 5000 }, (_, i) => `photo of the day ${String(i).padStart(4, '0')}'.jpg`);
    const cmd = selectionCommand('curl-tar', { ...plain, entries: names.map(file) });
    const bodies = [...cmd.matchAll(/ -d '([^']*)'/g)].map((m) => m[1]);
    expect(bodies.length).toBeGreaterThan(1);
    expect(Math.max(...bodies.map((b) => b.length))).toBeLessThanOrEqual(64 * 1024);
    // curl joins them with `&`, so no parameter may be cut in two.
    const params = bodies.join('&').split('&');
    expect(params.slice(0, 2)).toEqual(['path=/photos/2024/', 'format=tar']);
    expect(params.slice(2).map((p) => decodeURIComponent(p.replace('name=', '')))).toEqual(names);
    expect(cmd.startsWith(`curl -fL -o '2024.tar' -d '`)).toBe(true);
    expect(cmd.endsWith(`' '${URL}'`)).toBe(true);
  });

  it('puts the prefix in the URL, not in the folder', () => {
    setPrefixForTest('/files');
    expect(selectionCommand('curl-zip', picked)).toBe(
      `curl -fL -o '2024.zip' -d 'path=/photos/2024/&name=a.jpg&name=2025' 'http://192.168.1.24:8080/files/__serv/download'`,
    );
  });

  it('encodes names so the body holds no quote or backslash', () => {
    const names = ['a b', `it's`, 'say "hi"', 'a\\b', '100%', 'a&b', 'a+b', 'caf\u00e9'];
    const cmd = selectionCommand('curl-zip', { ...plain, path: `/it's/`, entries: names.map(file) });
    expect(cmd).toBe(
      `curl -fL -o 'it'\\''s.zip' -d 'path=/it%27s/&name=a%20b&name=it%27s&name=say%20%22hi%22&name=a%5Cb&name=100%25&name=a%26b&name=a%2Bb&name=caf%C3%A9' '${URL}'`,
    );
  });

  const flags = (cutDirs: number) =>
    `wget -r -l inf -np -nH --cut-dirs=${cutDirs} -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$'`;
  const base = 'http://192.168.1.24:8080/photos/2024';

  it('fetches files without recursion, so links in an HTML file are not followed', () => {
    const entries = [file('page.html'), file('a.jpg')];
    expect(selectionCommand('wget', { ...picked, entries })).toBe(
      `wget -N -P '2024' '${base}/page.html' '${base}/a.jpg'`,
    );
  });

  it('mirrors folders with wget, by their listings', () => {
    const entries = [{ name: '2025', isDir: true }];
    expect(selectionCommand('wget', { ...picked, entries })).toBe(`${flags(2)} -P '2024' '${base}/2025/?raw'`);
  });

  it('runs both for files and folders together', () => {
    expect(selectionCommand('wget', picked)).toBe(
      `wget -N -P '2024' '${base}/a.jpg' ; ${flags(2)} -P '2024' '${base}/2025/?raw'`,
    );
    expect(selectionCommand('wget', { ...picked, hidden: true, auth: true })).toBe(
      `wget -N --user=USER --ask-password -P '2024' '${base}/a.jpg' ; ` +
        `${flags(2)} --user=USER --ask-password -P '2024' '${base}/2025/?raw&hidden=1'`,
    );
  });

  it('counts the prefix in --cut-dirs, and quotes what wget gets', () => {
    setPrefixForTest('/files');
    const cmd = selectionCommand('wget', {
      ...plain,
      path: '/',
      rootName: `bob's`,
      entries: [file(`it's $HOME.txt`), { name: 'a\\b', isDir: true }],
    });
    expect(cmd).toBe(
      `wget -N -P 'bob'\\''s' 'http://192.168.1.24:8080/files/it%27s%20%24HOME.txt' ; ` +
        `${flags(1)} -P 'bob'\\''s' 'http://192.168.1.24:8080/files/a%5Cb/?raw'`,
    );
  });
});

describe('fileCommand', () => {
  const at = (path: string, auth = false) => fileCommand({ origin: 'http://h', path, auth });

  it('saves the file under its own name, prompting for a password only with logins', () => {
    expect(at('/photos/a.jpg')).toBe(`curl -fL -o 'a.jpg' 'http://h/photos/a.jpg'`);
    expect(at('/photos/a.jpg', true)).toBe(`curl -fL -u USER -o 'a.jpg' 'http://h/photos/a.jpg'`);
  });

  it.each([
    ['/d/a b.txt', `'a b.txt' 'http://h/d/a%20b.txt'`],
    [`/d/it's.txt`, `'it'\\''s.txt' 'http://h/d/it%27s.txt'`],
    ['/d/100%.txt', `'100%.txt' 'http://h/d/100%25.txt'`],
    ['/d/café.txt', `'café.txt' 'http://h/d/caf%C3%A9.txt'`],
    ['/d/a\\b', `'a_b' 'http://h/d/a%5Cb'`],
  ])('quotes and encodes %j', (path, rest) => {
    expect(at(path)).toBe(`curl -fL -o ${rest}`);
  });

  it('goes through the path prefix', () => {
    setPrefixForTest('/files');
    expect(at('/d/a.txt')).toBe(`curl -fL -o 'a.txt' 'http://h/files/d/a.txt'`);
  });
});
