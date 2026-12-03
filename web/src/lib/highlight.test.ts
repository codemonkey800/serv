import { describe, expect, it } from 'vitest';
import { escapeHtml, highlight, langFor, langLabel } from './highlight';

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
