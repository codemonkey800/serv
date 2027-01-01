// When the sources of a page last changed, for the sitemap and the structured data.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const run = promisify(execFile);

/**
 * Returns a function from paths, relative to `repoRoot`, to the UTC day (YYYY-MM-DD) of the last
 * commit that touched any of them. It gives null when git can't tell: no git, no repository, no
 * such commit, or a shallow clone, where every file seems to date from the oldest commit it has.
 */
export function gitDates(repoRoot) {
  const git = (...args) =>
    run('git', args, { cwd: repoRoot, env: { ...process.env, TZ: 'UTC' } }).then(
      ({ stdout }) => stdout.trim(),
      () => null,
    );
  const complete = git('rev-parse', '--is-shallow-repository').then((text) => text === 'false');
  return async (files) => {
    if (files.length === 0 || !(await complete)) return null;
    const format = ['--format=%cd', '--date=format-local:%Y-%m-%d'];
    return (await git('log', '-1', ...format, '--', ...files)) || null;
  };
}
