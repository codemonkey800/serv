import { describe, expect, it } from 'vitest';
import { escapeHtml, highlight, langFor, langLabel, lineTokenizer } from './highlight';

describe('langFor', () => {
  it.each([
    ['safe_path.rs', 'rust'],
    ['App.tsx', 'tsx'],
    ['index.TS', 'typescript'],
    ['x.mjs', 'javascript'],
    ['main.py', 'python'],
    ['run.sh', 'shellscript'],
    ['.zshrc', 'shellscript'],
    ['Cargo.toml', 'toml'],
    ['ci.yml', 'yaml'],
    ['a.hpp', 'cpp'],
    ['Program.cs', 'csharp'],
    ['build.gradle', 'groovy'],
    ['Dockerfile', 'docker'],
    ['web.dockerfile', 'docker'],
    ['Makefile', 'make'],
    ['.env', 'dotenv'],
    ['.env.local', 'dotenv'],
    ['data.json', 'json'],
    ['README.md', 'markdown'],
    ['/deep/path/to/lib.go', 'go'],
  ])('%s -> %s', (name, lang) => {
    expect(langFor(name)).toBe(lang);
  });

  it.each(['notes.txt', 'server.log', 'LICENSE', 'noext', 'weird.zzz', '.hidden'])('%s has no grammar', (name) => {
    expect(langFor(name)).toBeNull();
  });

  it('labels grammars for the chip', () => {
    expect(langLabel('rust')).toBe('Rust');
    expect(langLabel('cpp')).toBe('C++');
    expect(langLabel(null)).toBe('Plain text');
  });
});

describe('highlight', () => {
  it('returns one escaped line per source line without a grammar', async () => {
    const out = await highlight('a <b>\n& c', null, 'light');
    expect(out.split('\n')).toEqual(['a &lt;b&gt;', '&amp; c']);
  });

  it('colors tokens with the theme, one HTML fragment per line', async () => {
    const code = 'const x: number = 1;\n// <done>\n';
    const light = await highlight(code, 'typescript', 'light');
    const dark = await highlight(code, 'typescript', 'dark');
    const lines = light.split('\n');
    expect(lines).toHaveLength(3);
    expect(lines[0]).toMatch(/<span style="color:#[0-9A-Fa-f]{6}">const<\/span>/);
    expect(lines[1]).toContain('&lt;done&gt;');
    expect(lines[1]).not.toContain('<done>');
    expect(dark).not.toBe(light);
    expect(dark.replace(/<[^>]+>/g, '')).toBe(light.replace(/<[^>]+>/g, ''));
  });

  it('escapes HTML specials', () => {
    expect(escapeHtml('<a href="x">&</a>')).toBe('&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;');
  });
});

describe('lineTokenizer', () => {
  const TS = ['const a = 1;', '/* open', 'still a comment', 'end */ const b = 2;', 'let c = 3;'];

  it('is null without a grammar', async () => {
    expect(await lineTokenizer(null, 'light')).toBeNull();
    expect(await lineTokenizer('no-such-lang', 'light')).toBeNull();
  });

  it('resumed halves equal a whole-file pass, line for line', async () => {
    const tok = (await lineTokenizer('typescript', 'light'))!;
    const whole = (await highlight(TS.join('\n'), 'typescript', 'light')).split('\n');
    for (const split of [1, 2, 3, 4]) {
      const first = tok.tokenize(TS.slice(0, split).join('\n'));
      const second = tok.tokenize(TS.slice(split).join('\n'), first.state);
      expect([...first.lines, ...second.lines]).toEqual(whole);
    }
  });

  it('compares states', async () => {
    const tok = (await lineTokenizer('typescript', 'dark'))!;
    const a = tok.tokenize('const a = 1;\nlet b = 2;').state;
    const b = tok.tokenize('function f() {}\n// hi').state;
    const open = tok.tokenize('const a = 1;\n/* open').state;
    expect(tok.same(undefined, undefined)).toBe(true);
    expect(tok.same(a, b)).toBe(true);
    expect(tok.same(a, open)).toBe(false);
    expect(tok.same(undefined, a)).toBe(false);
    expect(tok.same(a, undefined)).toBe(false);
  });

  it('leaves a very long line as plain text and still highlights the next one', async () => {
    const tok = (await lineTokenizer('typescript', 'light'))!;
    const long = 'const ' + 'x'.repeat(2500) + ' = <1>;';
    const { lines } = tok.tokenize(`${long}\nconst y = 1;`);
    expect(lines).toHaveLength(2);
    expect(lines[0]).not.toContain('<span');
    expect(lines[0]).toContain('&lt;1&gt;');
    expect(lines[1]).toMatch(/<span style="color:#[0-9A-Fa-f]{6}">const<\/span>/);
  });

  it('colours a very long line the same in highlight() and in the line tokenizer', async () => {
    const tok = (await lineTokenizer('typescript', 'light'))!;
    const code = `const ${'x'.repeat(2500)} = <1>;\nconst y = 1;`;
    expect((await highlight(code, 'typescript', 'light')).split('\n')).toEqual(tok.tokenize(code).lines);
  });
});
