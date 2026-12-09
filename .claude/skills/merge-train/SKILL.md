---
name: merge-train
description: |
  Merge a set of reviewed, ready PRs one at a time with Nexus sessions. This session only
  checks the PRs and launches: a new root session, the MERGE COORDINATOR, picks the order
  from which PRs conflict with which, and hands each PR to one fresh sub-session that
  rebases it, resolves conflicts, runs the checks, merges, closes the issue and waits for
  CI on the base branch. The coordinator verifies, cleans up the worktree and branch, and
  moves to the next. Use when the user types /merge-train, or says "merge the wave",
  "merge all the ready PRs", "merge these PRs in the right order", "start the merge
  train", "start a merge coordinator", or "how is the merge train going".
user-invocable: true
argument-hint: "[PR numbers, or 'all'; or 'status'; or 'resume'; optional model overrides]"
---

# merge-train

Three tiers. This session checks and launches. The coordinator routes. Only the
sub-sessions touch a branch.

```mermaid
flowchart TD
  launch["This session: preflight,<br/>brief, launch"] --> pick["Coordinator: fetch, run the<br/>conflict report, pick the next PR"]
  pick --> spawn["One fresh sub-session<br/>in that PR's worktree"]
  spawn --> rebase["Sub: rebase on base,<br/>resolve conflicts"]
  rebase --> checks["Sub: run checks, push,<br/>wait for PR CI"]
  checks --> merge["Sub: merge,<br/>close the issue"]
  merge --> baseCi["Sub: wait for CI on base"]
  baseCi --> verify["Coordinator: verify, archive the sub,<br/>remove worktree and branch, pull base"]
  verify --> more{"PRs left?"}
  more -->|"yes"| pick
  more -->|"no"| summary["Final summary"]
```

Input: <args> #$ARGUMENTS </args>

| Args | Do |
|---|---|
| Empty, "all", or PR numbers | Steps 1–3 |
| "start" after a preflight | Step 3 |
| "status", "how is it going" | Step 5 |
| "resume", or a train that stopped | Step 6 |

Before anything, read the project memory for standing rules (PR policy, models, what must
not be committed). Memory and the user's words win over the defaults here.

## Defaults

| Thing | Default |
|---|---|
| Coordinator | New root session in the primary checkout, `opus` / `medium` |
| Merge sub-session | `opus` / `medium`, a fresh one per PR and per retry, 1 live at a time |
| Order | The coordinator works it out again every round; nobody fixes it up front |
| Merge method | Whatever the repo allows (`--squash`, `--merge` or `--rebase`) |
| Issue | Closed by the sub-session after the merge, with "Done in <PR link>" |
| Human in the loop | One "start". After that only when a stop condition hits |
| CI job cancelled in the runner queue | Re-run, at most twice. Not a stop |
| A job that ran and failed on the base | Stop the train |

Config override shape, one entry per control:
`{"source":"config_option","configId":"model","valueId":"opus"}` and
`{"source":"config_option","configId":"effort","valueId":"medium"}`.

## 1. Preflight (read-only)

1. **Which PRs.** The numbers in the args, else every open PR that isn't a draft:
   `gh pr list --state open --json number,title,isDraft,headRefName,mergeStateStatus,additions,deletions,changedFiles,body`.
2. **Each PR.**

   | Check | How |
   |---|---|
   | Not a draft | `isDraft` from the list |
   | CI green | `gh pr checks <PR>` |
   | Its issue | `Refs #N` in the body; none is fine |
   | Its worktree | `git worktree list --porcelain`, matched by branch. None: `nexus_create_worktree` with `mode: "existing"`, `enter: false` |
   | Nothing uncommitted in the worktree | `git -C <WT> status --porcelain --untracked-files=no` is empty |
   | Reviewed by the user | Their words, or the orchestrator's handoff. If you can't tell, ask in step 2 |

3. **The base.** The primary checkout (first entry of `git worktree list`) is on the base
   branch and clean; `git pull --ff-only`. The last CI run on the base is green:
   `gh run list --branch <base> --limit 3`. A train never starts on a red base.
4. **Conflicts.** `git fetch origin --prune`, then
   `python3 <PRIMARY>/.claude/skills/merge-train/scripts/conflicts.py origin/<base> '#<PR>=origin/<branch>' ...`.
   It prints which PRs conflict with the base and with each other, the files, and the first pick.
5. **What git can't see.** This is the part written by hand, and it is what the train's
   quality depends on. Look for:
   - Files two or more PRs touch:
     `for b in <branches>; do git diff --name-only origin/<base>...origin/$b; done | sort | uniq -c | awk '$1>1'`.
   - A rule one PR adds that another PR breaks: a test that fails when a flag, route or key
     isn't covered; a field or function one PR renames and another reads.
   - Docs every PR edits, where both sides' text has to stay.
6. **Sessions.** `nexus_session_list` with the repo as `cwd_filter`: note the issue
   orchestrators idle at their handoff for these PRs, and any live sub-session of theirs.
   `nexus_session_limits`: the train needs 2 free slots (coordinator + 1 sub).

A PR that fails a check (draft, red CI, not reviewed, an orchestrator still working on it)
is left out and reported. Don't fix it here.

## 2. Confirm

Merging can't be undone, so get one explicit "start" unless the user's request already
named these PRs to merge. Show:

- A table in the expected order: PR, issue, size, what it conflicts with.
- The interactions from step 1.5, one line each.
- Which orchestrator sessions will be archived, and any PR left out and why.

Ask nothing else.

## 3. Launch

1. **Repo facts.**

   | Fact | How |
   |---|---|
   | `REPO`, `BASE` | `gh repo view --json nameWithOwner,defaultBranchRef` |
   | `PRIMARY` | First entry of `git worktree list` |
   | `MERGE_FLAG` | `gh api repos/{owner}/{repo}` → the allowed method |
   | `CHECKS` | The exact commands from the CI workflow files, the way CI runs them, plus setup a worktree may lack. One sentence-style string ending in a full stop |
   | `CI_NOTES` | What a pass looks like when it isn't obvious, e.g. which jobs a docs-only change runs. One or two sentences |
   | `RULES` | What must never be committed or touched, as a sentence |

2. **Render.** Write a vars JSON in a temp dir outside the repo and run
   `python3 <PRIMARY>/.claude/skills/merge-train/scripts/render.py vars.json ~/.claude/orchestrators/<repo-name>/`.
   It fills `reference/coordinator-template.md`, writes `merge-train-<SLUG>.md`, and fails
   on any unfilled placeholder.

   | Key | Holds |
   |---|---|
   | `LABEL`, `SLUG` | "wave 3" and "wave3", or a short name for the batch |
   | `REPO PRIMARY BASE MERGE_FLAG CHECKS CI_NOTES RULES` | The facts above |
   | `SUB_CFG` | The sub-session override array, as a JSON string |
   | `LAUNCH_STATE` | Bullets: the base commit, the conflict report's result, the expected order |
   | `NOTES` | Bullets: the interactions from step 1.5, each naming the PRs involved and which one has to act |
   | `NEXT` | One bullet's text for the final summary, e.g. "A note on which issues this unblocks: …" |
   | `prs[]` | Per PR: `PR ISSUE TITLE BRANCH WT SIZE` (`ISSUE` null when there is none) |

3. **Archive the issue orchestrators** for these PRs in one `nexus_session_archive` call.
   The coordinator takes over their merge step, and two sessions must not both own it.
   Their handoff messages stay readable in the archive.
4. **Re-check, then create the coordinator** with one `nexus_session_create` entry:
   - Re-check first: the base is still clean and the PRs are still open and green.
   - `kind: "root"`, `agent: "claude"`, `cwd`: `PRIMARY`
   - `title`: `<Label> merge coordinator`
   - `config_overrides`: the coordinator model and effort
   - `initial_prompt`: "You are the merge coordinator for <label> of <repo>: <count> ready
     PRs (<numbers>) to merge one at a time, each by a fresh sub-session. Your full
     instructions are in <path to merge-train-SLUG.md>. Read that file now and follow it
     exactly, through the final summary. The user has approved merging all of them. Don't
     ask them anything unless one of the file's stop conditions hits."
5. Report the steps done in a table, the expected order, and when the user will hear from
   it. Then **stop**. Don't poll: the coordinator surfaces in the sidebar when it finishes
   or stops.

## 4. Who does what

The full contract is `reference/coordinator-template.md`. In short:

| Step | Who |
|---|---|
| Fetch, run the conflict report, pick the next PR | Coordinator |
| Work out what the PRs already merged mean for this one, and brief the sub | Coordinator |
| Rebase (or merge the base in), resolve conflicts keeping both sides' intent | Sub |
| Run the checks, fix failures, push, wait for PR CI | Sub |
| Merge, close the issue, wait for CI on the base | Sub |
| Verify merged, closed and green; archive the sub | Coordinator |
| Remove the worktree and branch, pull the base | Coordinator (the sub's cwd is the worktree) |
| Final summary, including what merged that wasn't in the reviewed diffs | Coordinator |

## 5. Status

Verify instead of trusting the coordinator's messages:

| Check | How |
|---|---|
| Which PRs merged | `gh pr list --state all --json number,state,mergeCommit` for the train's PRs |
| Issues closed | `gh issue view <N> --json state` |
| Base green at each merge commit | `gh run list --commit <sha> --json name,status,conclusion` |
| One sub-session live at most | `nexus_session_list`; `parentSessionId` = the coordinator |
| Worktrees and branches gone for merged PRs | `git worktree list`, `git branch`, `git ls-remote --heads origin` |
| Primary checkout clean and up to date | `git status -sb` |

Report a table (order, PR, issue, merge commit, CI, issue state), then what is still to
merge, then anything that looks wrong.

## 6. After a stop

A stopped train leaves the remaining PRs, worktrees and branches in place.

1. Read the coordinator's stop report and verify it as in step 5.
2. The fix is the user's call. A red base usually wants its own fix PR, not a patch inside
   the train.
3. To carry on: archive the stopped coordinator, run the preflight again for the PRs still
   open, and launch a new coordinator with a new `SLUG`. Put what already merged in this
   train into `NOTES`, so the first sub-session is briefed on it.

## Gotchas learned the hard way

- **A clean rebase isn't proof.** In wave 2 one PR replaced a `writable` field with `can`
  and another, already merged, still read `writable`: no textual conflict, a compile error.
  A third PR added a test that fails for any flag without a config key, and the PR after it
  added four flags. Both were caught only because the brief named them. Step 1.5 and the
  coordinator's per-round briefing are where a train succeeds or fails.
- **What merges isn't exactly what was reviewed.** Conflict fixes and glue code land after
  the user's review. The sub-session is told to keep them minimal and to stop if a redesign
  is needed, and the final summary lists every one.
- **GitHub abandons queued jobs.** A macOS job sat about 15 minutes waiting for a runner and
  was cancelled without starting, which turned the base red twice in one train. That is a
  re-run, not a stop. A job that ran and failed is a stop.
- **`nexus_session_wait` for 120 seconds or more timed out in the tool client.** The
  template uses 90 and loops.
- **Sub-session reports arrive twice.** Once from the wait, and again as a message when the
  coordinator goes idle, often after its final summary. The second copy needs one line.
- **The coordinator shouldn't poll GitHub while the sub-session waits on CI.** Wave 2's ran
  its own `gh` polling loops next to the sub-session's, watching the same runs twice.
- **GitHub may delete the remote branch on merge**, so `git push origin --delete` failing
  with "remote ref does not exist" is fine.
- **`git worktree remove` refuses when build output is present.** Check that no tracked
  file changed, then `--force`.
- **Don't coordinate in this session.** A train is long and one-directional. Keeping it in
  its own root session leaves this one free for the backlog.
