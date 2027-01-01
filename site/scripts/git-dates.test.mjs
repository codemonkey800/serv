import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { gitDates } from './git-dates.mjs';

async function temporary(t) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'serv-dates-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  return root;
}

// A repository with a.md committed on one day and b.md on a later one.
async function repository(t) {
  const root = await temporary(t);
  const git = (args, date) =>
    execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args], {
      cwd: root,
      stdio: 'pipe',
      env: { ...process.env, GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date },
    });
  const commit = async (file, date) => {
    await fs.writeFile(path.join(root, file), file);
    git(['add', file], date);
    git(['-c', 'commit.gpgsign=false', 'commit', '-m', file], date);
  };
  git(['init', '-q']);
  await commit('a.md', '2024-01-02T12:00:00+00:00');
  // Already the next day in UTC.
  await commit('b.md', '2024-03-04T23:00:00-05:00');
  return root;
}

test('dates files by the last commit that touched them, in UTC', async (t) => {
  const dateOf = gitDates(await repository(t));
  assert.equal(await dateOf(['a.md']), '2024-01-02');
  assert.equal(await dateOf(['b.md']), '2024-03-05');
  assert.equal(await dateOf(['a.md', 'b.md']), '2024-03-05');
});

test('gives no date to a file that was never committed', async (t) => {
  const root = await repository(t);
  await fs.writeFile(path.join(root, 'new.md'), 'new');
  assert.equal(await gitDates(root)(['new.md']), null);
  assert.equal(await gitDates(root)([]), null);
});

test('gives no date outside a repository or in a shallow clone', async (t) => {
  const plain = await temporary(t);
  assert.equal(await gitDates(plain)(['a.md']), null);

  const origin = pathToFileURL(await repository(t)).href;
  const clone = path.join(plain, 'clone');
  execFileSync('git', ['clone', '-q', '--depth=1', origin, clone], { stdio: 'pipe' });
  assert.equal(await gitDates(clone)(['a.md']), null);
});
