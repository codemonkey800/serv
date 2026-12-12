import type { GrammarState, HighlighterCore, LanguageRegistration, ThemedToken } from 'shiki/core';

type LangModule = { default: LanguageRegistration[] };

/**
 * Shiki grammars, each a dynamic import so it loads on first use. Grammars that embed others
 * (vue, svelte, markdown) import their dependencies themselves.
 */
const GRAMMARS: Record<string, () => Promise<LangModule>> = {
  astro: () => import('shiki/langs/astro.mjs'),
  bat: () => import('shiki/langs/bat.mjs'),
  c: () => import('shiki/langs/c.mjs'),
  clojure: () => import('shiki/langs/clojure.mjs'),
  cmake: () => import('shiki/langs/cmake.mjs'),
  cpp: () => import('shiki/langs/cpp.mjs'),
  csharp: () => import('shiki/langs/csharp.mjs'),
  css: () => import('shiki/langs/css.mjs'),
  dart: () => import('shiki/langs/dart.mjs'),
  diff: () => import('shiki/langs/diff.mjs'),
  docker: () => import('shiki/langs/docker.mjs'),
  dotenv: () => import('shiki/langs/dotenv.mjs'),
  elixir: () => import('shiki/langs/elixir.mjs'),
  erlang: () => import('shiki/langs/erlang.mjs'),
  fish: () => import('shiki/langs/fish.mjs'),
  fsharp: () => import('shiki/langs/fsharp.mjs'),
  go: () => import('shiki/langs/go.mjs'),
  graphql: () => import('shiki/langs/graphql.mjs'),
  groovy: () => import('shiki/langs/groovy.mjs'),
  haskell: () => import('shiki/langs/haskell.mjs'),
  hcl: () => import('shiki/langs/hcl.mjs'),
  html: () => import('shiki/langs/html.mjs'),
  ini: () => import('shiki/langs/ini.mjs'),
  java: () => import('shiki/langs/java.mjs'),
  javascript: () => import('shiki/langs/javascript.mjs'),
  json: () => import('shiki/langs/json.mjs'),
  jsonc: () => import('shiki/langs/jsonc.mjs'),
  jsx: () => import('shiki/langs/jsx.mjs'),
  julia: () => import('shiki/langs/julia.mjs'),
  kotlin: () => import('shiki/langs/kotlin.mjs'),
  latex: () => import('shiki/langs/latex.mjs'),
  less: () => import('shiki/langs/less.mjs'),
  lua: () => import('shiki/langs/lua.mjs'),
  make: () => import('shiki/langs/make.mjs'),
  markdown: () => import('shiki/langs/markdown.mjs'),
  nginx: () => import('shiki/langs/nginx.mjs'),
  nix: () => import('shiki/langs/nix.mjs'),
  'objective-c': () => import('shiki/langs/objective-c.mjs'),
  ocaml: () => import('shiki/langs/ocaml.mjs'),
  perl: () => import('shiki/langs/perl.mjs'),
  php: () => import('shiki/langs/php.mjs'),
  powershell: () => import('shiki/langs/powershell.mjs'),
  properties: () => import('shiki/langs/properties.mjs'),
  proto: () => import('shiki/langs/proto.mjs'),
  python: () => import('shiki/langs/python.mjs'),
  r: () => import('shiki/langs/r.mjs'),
  ruby: () => import('shiki/langs/ruby.mjs'),
  rust: () => import('shiki/langs/rust.mjs'),
  scala: () => import('shiki/langs/scala.mjs'),
  scss: () => import('shiki/langs/scss.mjs'),
  shellscript: () => import('shiki/langs/shellscript.mjs'),
  sql: () => import('shiki/langs/sql.mjs'),
  svelte: () => import('shiki/langs/svelte.mjs'),
  swift: () => import('shiki/langs/swift.mjs'),
  terraform: () => import('shiki/langs/terraform.mjs'),
  toml: () => import('shiki/langs/toml.mjs'),
  tsx: () => import('shiki/langs/tsx.mjs'),
  typescript: () => import('shiki/langs/typescript.mjs'),
  vim: () => import('shiki/langs/vim.mjs'),
  vue: () => import('shiki/langs/vue.mjs'),
  xml: () => import('shiki/langs/xml.mjs'),
  yaml: () => import('shiki/langs/yaml.mjs'),
  zig: () => import('shiki/langs/zig.mjs'),
};

/** Extension (lowercase, no dot) to grammar id. */
const BY_EXT: Record<string, string> = {};
const ext = (lang: string, exts: string) => {
  for (const x of exts.split(' ')) BY_EXT[x] = lang;
};
ext('astro', 'astro');
ext('bat', 'bat cmd');
ext('c', 'c h');
ext('clojure', 'clj cljs cljc edn');
ext('cmake', 'cmake');
ext('cpp', 'cc cpp cxx hpp hh hxx ino');
ext('csharp', 'cs');
ext('css', 'css');
ext('dart', 'dart');
ext('diff', 'diff patch');
ext('dotenv', 'env');
ext('elixir', 'ex exs');
ext('erlang', 'erl hrl');
ext('fish', 'fish');
ext('fsharp', 'fs fsi fsx');
ext('go', 'go');
ext('graphql', 'graphql gql');
ext('groovy', 'groovy gradle');
ext('haskell', 'hs');
ext('hcl', 'hcl');
ext('html', 'html htm');
ext('ini', 'ini cfg conf');
ext('java', 'java');
ext('javascript', 'js mjs cjs');
ext('json', 'json geojson webmanifest');
ext('jsonc', 'jsonc');
ext('jsx', 'jsx');
ext('julia', 'jl');
ext('kotlin', 'kt kts');
ext('latex', 'tex');
ext('less', 'less');
ext('lua', 'lua');
ext('make', 'mk mak');
ext('markdown', 'md markdown');
ext('nix', 'nix');
ext('objective-c', 'm');
ext('ocaml', 'ml mli');
ext('perl', 'pl pm');
ext('php', 'php');
ext('powershell', 'ps1 psm1');
ext('properties', 'properties');
ext('proto', 'proto');
ext('python', 'py pyi pyw');
ext('r', 'r');
ext('ruby', 'rb rake gemspec');
ext('rust', 'rs');
ext('scala', 'scala sc');
ext('scss', 'scss');
ext('shellscript', 'sh bash zsh ksh');
ext('sql', 'sql');
ext('svelte', 'svelte');
ext('swift', 'swift');
ext('terraform', 'tf tfvars');
ext('toml', 'toml');
ext('tsx', 'tsx');
ext('typescript', 'ts mts cts');
ext('vim', 'vim');
ext('vue', 'vue');
ext('xml', 'xml svg xsd xsl plist csproj');
ext('yaml', 'yaml yml');
ext('zig', 'zig');

/** Whole file names (lowercase) that say their language without an extension. */
const BY_NAME: Record<string, string> = {
  dockerfile: 'docker',
  containerfile: 'docker',
  makefile: 'make',
  gnumakefile: 'make',
  cmakelists: 'cmake',
  'cmakelists.txt': 'cmake',
  gemfile: 'ruby',
  rakefile: 'ruby',
  '.bashrc': 'shellscript',
  '.zshrc': 'shellscript',
  '.profile': 'shellscript',
  '.bash_profile': 'shellscript',
  '.gitconfig': 'ini',
  '.editorconfig': 'ini',
  '.npmrc': 'ini',
  '.env': 'dotenv',
  'cargo.lock': 'toml',
  'nginx.conf': 'nginx',
  '.vimrc': 'vim',
};

/** The Shiki grammar id for a file name, or null for plain text. */
export function langFor(name: string): string | null {
  const base = (name.split('/').pop() ?? name).toLowerCase();
  const named = BY_NAME[base];
  if (named) return named;
  if (base.startsWith('dockerfile.') || base.endsWith('.dockerfile')) return 'docker';
  if (base.startsWith('.env.')) return 'dotenv';
  const i = base.lastIndexOf('.');
  if (i <= 0) return null;
  return BY_EXT[base.slice(i + 1)] ?? null;
}

/** Human label for a grammar id, as the code viewer's chip shows it. */
const LABELS: Record<string, string> = {
  bat: 'Batch',
  c: 'C',
  cpp: 'C++',
  csharp: 'C#',
  css: 'CSS',
  docker: 'Dockerfile',
  dotenv: '.env',
  fsharp: 'F#',
  graphql: 'GraphQL',
  hcl: 'HCL',
  html: 'HTML',
  ini: 'INI',
  javascript: 'JavaScript',
  json: 'JSON',
  jsonc: 'JSON with comments',
  jsx: 'JSX',
  latex: 'LaTeX',
  less: 'Less',
  make: 'Makefile',
  'objective-c': 'Objective-C',
  ocaml: 'OCaml',
  php: 'PHP',
  powershell: 'PowerShell',
  proto: 'Protocol Buffers',
  r: 'R',
  scss: 'SCSS',
  shellscript: 'Shell',
  sql: 'SQL',
  toml: 'TOML',
  tsx: 'TSX',
  typescript: 'TypeScript',
  xml: 'XML',
  yaml: 'YAML',
};

export function langLabel(lang: string | null): string {
  if (!lang) return 'Plain text';
  return LABELS[lang] ?? lang.charAt(0).toUpperCase() + lang.slice(1);
}

let core: Promise<HighlighterCore> | undefined;
const loading = new Map<string, Promise<void>>();

function highlighter(): Promise<HighlighterCore> {
  core ??= Promise.all([
    import('shiki/core'),
    import('shiki/engine/javascript'),
    import('shiki/themes/github-light.mjs'),
    import('shiki/themes/github-dark.mjs'),
  ]).then(([{ createHighlighterCore }, { createJavaScriptRegexEngine }, light, dark]) =>
    createHighlighterCore({
      themes: [light.default, dark.default],
      langs: [],
      engine: createJavaScriptRegexEngine(),
    }),
  );
  return core;
}

function loadLang(h: HighlighterCore, lang: string): Promise<void> {
  let p = loading.get(lang);
  if (!p) {
    const load = GRAMMARS[lang];
    p = load ? load().then((m) => h.loadLanguage(...m.default)) : Promise.resolve();
    // A failed chunk load is retried on the next call.
    p.catch(() => loading.delete(lang));
    loading.set(lang, p);
  }
  return p;
}

const ESC: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' };
export function escapeHtml(s: string): string {
  return s.replace(/[&<>"]/g, (c) => ESC[c]);
}

function tokenHtml(t: ThemedToken): string {
  const css: string[] = [];
  if (t.color) css.push(`color:${t.color}`);
  const fs = t.fontStyle ?? 0;
  if (fs & 1) css.push('font-style:italic');
  if (fs & 2) css.push('font-weight:bold');
  if (fs & 4) css.push('text-decoration:underline');
  const text = escapeHtml(t.content);
  return css.length ? `<span style="${css.join(';')}">${text}</span>` : text;
}

const THEME_NAME = { light: 'github-light', dark: 'github-dark' } as const;

/** Lines longer than this are not tokenized: they come back as one unstyled token. */
const MAX_LINE = 2000;

/** The grammar state after some lines. Opaque outside this module; undefined is the start of a file. */
export type TokenState = GrammarState | undefined;

export interface LineTokenizer {
  /** Tokenizes `code` starting in `state`. One HTML fragment per line, as `highlight` gives, and the state after the last line. Synchronous. */
  tokenize(code: string, state?: TokenState): { lines: string[]; state: TokenState };
  /** Whether tokenizing from `a` or from `b` gives the same result. False when it can't tell. */
  same(a: TokenState, b: TokenState): boolean;
}

/** Loads the highlighter and the grammar. Null for a null or unknown language. */
export async function lineTokenizer(lang: string | null, theme: 'light' | 'dark'): Promise<LineTokenizer | null> {
  if (!lang || !GRAMMARS[lang]) return null;
  const h = await highlighter();
  await loadLang(h, lang);
  const themeName = THEME_NAME[theme];
  return {
    tokenize(code, state) {
      const result = h.codeToTokens(code, {
        lang,
        theme: themeName,
        grammarState: state,
        tokenizeMaxLineLength: MAX_LINE,
      });
      return {
        lines: result.tokens.map((line) => line.map(tokenHtml).join('')),
        state: result.grammarState,
      };
    },
    same(a, b) {
      if (!a || !b) return !a && !b;
      // getInternalStack is Shiki-internal (marked @internal) and may change shape. A missing stack or
      // `equals` gives false, which is safe: the caller then just keeps re-tokenizing instead of stopping early.
      const sa = a.getInternalStack(themeName);
      const sb = b.getInternalStack(themeName);
      if (!sa || !sb || typeof sa.equals !== 'function') return false;
      return sa.equals(sb);
    },
  };
}

/**
 * Highlights `code` and returns one HTML fragment per source line, joined with `\n`. Each line's
 * markup is self-contained, so `split('\n')` gives the lines. A null or unknown language returns
 * the escaped text. Token colors are inline styles from github-light or github-dark.
 */
export async function highlight(code: string, lang: string | null, theme: 'light' | 'dark'): Promise<string> {
  if (!lang || !GRAMMARS[lang]) return code.split(/\r?\n/).map(escapeHtml).join('\n');
  const h = await highlighter();
  await loadLang(h, lang);
  const { tokens } = h.codeToTokens(code, {
    lang,
    theme: theme === 'dark' ? 'github-dark' : 'github-light',
    // The same limit as `lineTokenizer`, so the viewer and the editor colour a very long line the same way.
    tokenizeMaxLineLength: MAX_LINE,
  });
  return tokens.map((line) => line.map(tokenHtml).join('')).join('\n');
}
