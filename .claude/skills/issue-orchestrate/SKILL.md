---
name: issue-orchestrate
description: |
  Work a GitHub issue backlog in parallel waves with Nexus sessions. This session becomes
  the SUPER-ORCHESTRATOR: it reads every open issue, maps blockers and file overlap, picks
  a wave of issues that can run at once, then launches one autonomous ORCHESTRATOR root
  session per issue, each in its own worktree. Each orchestrator runs plan → build → draft
  PR → review → fix → ready with a fresh sub-session per step, stops once for the user's
  code review, and merges and closes the issue on their go-ahead. Use when the user types
  /issue-orchestrate, or says "start orchestrators for these issues", "work the open
  issues in parallel", "launch wave 2", "what issues can we run in parallel", or "how did
  the wave go".
user-invocable: true
argument-hint: "[issue numbers, or 'next wave', or 'status'; optional model overrides]"
---

# issue-orchestrate

Two tiers. This session only triages, launches and audits. It builds nothing.

```mermaid
flowchart TD
  sup["Super-orchestrator<br/>(this session)"] -->|"worktree + root session per issue"| orchA["Orchestrator: issue A"]
  sup --> orchB["Orchestrator: issue B"]
  orchA --> plan["Plan sub"] --> build["Task subs"] --> pr["Draft PR"] --> review["Review sub"] --> fix["Fix sub"] --> ready["PR ready, wait for user"]
  ready -->|"go ahead"| merge["Merge, close issue, clean up"]
```

Input: <args> #$ARGUMENTS </args>

| Args | Do |
|---|---|
| Empty, or a question about the backlog | Steps 1–2 |
| Issue numbers, or "start" after a triage | Steps 2–4 for those issues |
| "next wave" | Step 7 |
| "status", "how did it go" | Step 5 |

Before anything, read the project memory for standing rules (PR policy, models, what must
not be committed). Memory and the user's words win over the defaults here.

## Defaults

| Thing | Default |
|---|---|
| PRs | One per issue. `Refs #N`, never `Closes`, so the issue stays open until the user has reviewed |
| Human in the loop | Once per issue: after the PR is marked ready. Never before |
| Open decisions | Take the recommended option, record it in the plan doc |
| Orchestrator | `opus` / `medium` (it routes and reads summaries) |
| Plan sub-session | `fable` / `high` |
| Build, fix, conflict sub-sessions | `sonnet` / `high` |
| Review sub-session | `fable` / `high` |
| Live sub-sessions per orchestrator | 2 |
| Wave size | Up to 6 orchestrators (6 + 12 sub-sessions = 18 slots at peak) |
| Plan docs | Local only, in a git-ignored dir. Never committed |

Config override shape, one entry per control:
`{"source":"config_option","configId":"model","valueId":"fable"}` and
`{"source":"config_option","configId":"effort","valueId":"high"}`.

## 1. Triage (read-only)

1. `gh issue list --state open --limit 100 --json number,title,labels,body` and
   `gh pr list --state open`. Read the bodies, not just titles.
2. Pull blockers from "Depends on" / "Blocked by" lines and `#N` references, plus any design
   doc that says which issue builds what. Epics and tracking issues are not work items.
3. Group into **lanes**: issues that touch the same code go in one lane and run in sequence;
   different lanes run in parallel. Name the hot files several issues share (CLI flag
   structs, config, routers) and keep at most two open branches editing the same hot file.
4. Cut **waves**: wave 1 is unblocked issues, one per lane, up to the wave size. Later waves
   list what each waits on.

Report: the recommended wave first, then a table per lane with issue, one line on what it
is for, and blockers; a dependency diagram; what is held and why.

## 2. Confirm the wave

Launching spends session slots and tokens, so get one explicit "start" for the wave unless
the user already gave it. Show issue, branch name, and anything that differs from the
defaults. Ask nothing else: take the recommendation on every other open question.

## 3. Launch

Collect the repo facts once:

| Fact | How |
|---|---|
| `REPO`, `BASE` | `gh repo view --json nameWithOwner,defaultBranchRef` |
| `PRIMARY` | First entry of `git worktree list`. Must be on `BASE`; `git fetch` first |
| `CHECKS` | The exact commands from the CI workflow files, plus setup the worktree lacks (e.g. no `node_modules`) |
| `DOCS` | The architecture / design docs a planner should read |
| `MERGE_FLAG` | `gh api repos/{owner}/{repo}` → the allowed method: `--squash`, `--merge` or `--rebase` |
| `PLAN_DIR` | `.nexus/plans`. Verify with `git check-ignore -q .nexus/plans/x.md`; if it isn't ignored, add `/.nexus/` to `.git/info/exclude` (shared by all worktrees) |

Then, for the whole wave:

1. **Worktrees.** One `nexus_create_worktree` per issue: `mode: "new"`, `enter: false`,
   branch `feat/<slug>` (or `fix/`, `chore/`, `docs/`). Keep the returned paths.
2. **Issue context.** Write 3–6 bullets per issue: the exact scope, decisions already made,
   what to leave for later issues, and **which sibling orchestrators in this wave touch the
   same files** (so it expects a rebase). This is the only part written by hand.
3. **Render.** Write a vars JSON and run
   `python3 <PRIMARY>/.claude/skills/issue-orchestrate/scripts/render.py vars.json ~/.claude/orchestrators/<repo-name>/`
   (keep `vars.json` outside the repo, e.g. in a temp dir).
   It fills `reference/orchestrator-template.md`, writes `issue-<N>.md` per issue, and fails
   on any unfilled placeholder. Keys: shared `REPO PRIMARY BASE CHECKS DOCS PLAN_DIR
   MERGE_FLAG MAX_LIVE PLAN_CFG BUILD_CFG REVIEW_CFG`; per issue `N TITLE BRANCH WT SLUG
   CONTEXT`. The `*_CFG` values are the JSON override arrays as strings.
4. **Create the orchestrators in ONE `nexus_session_create` call** (max 10 per call), each:
   - `kind: "root"`, `agent: "claude"`, `cwd`: the worktree path
   - `title`: `#<N> <short title> — orchestrator`
   - `config_overrides`: the orchestrator model and effort
   - `initial_prompt`: "You are the autonomous orchestrator for <repo> issue #N (<title>).
     Your full instructions are in <path to issue-N.md>. Read that file now and follow it
     exactly, from step 1 through the step 6 handoff. Don't ask the user anything before
     the handoff."
5. Check the create results (entries fail alone; a full slot pool needs the user to archive
   old sessions). Report a table of issue, session title and branch, then **stop**. Don't
   poll: each orchestrator surfaces in the sidebar at its handoff.

## 4. What each orchestrator does

The full contract is `reference/orchestrator-template.md`. In short:

| Step | Who | Human? |
|---|---|---|
| 1. Plan doc in the worktree (local, uncommitted) | Plan sub | No |
| 2. One sub-session per task, parallel when independent and file-disjoint | Build subs | No |
| 3. Rebase, push, open a draft PR with `Refs #N` | Orchestrator | No |
| 4. Review the PR, findings only | Review sub | No |
| 5. Implement all findings, one round, then `gh pr ready` | Fix sub | No |
| 6. Hand off: PR link, decisions, findings, next steps | Orchestrator | **Waits** |
| 7. On go-ahead: rebase if behind, merge, close the issue, remove worktree and branch, final summary | Orchestrator | No |

Every sub-session is fresh and is archived the moment its result is read. At the end only
the orchestrator session is left.

## 5. Audit a wave

When asked how it went, verify instead of trusting the handoff messages:

| Check | How |
|---|---|
| A PR per issue, not draft | `gh pr list --state all --json number,isDraft,headRefName,mergeable,body` |
| CI green | `gh pr checks <PR>` |
| `Refs`, not `Closes`; issues still open | Grep the PR bodies; `gh issue view N --json state` |
| Not behind base | `git rev-list --count origin/<branch>..origin/<base>` |
| No plan doc in any branch | `git ls-tree -r --name-only origin/<branch> <PLAN_DIR>` is empty |
| No live sub-sessions | `nexus_session_list` with the repo as `cwd_filter`; none with a wave orchestrator as `parentSessionId` |
| Models as specified | Spot-check a few archived subs with `nexus_session_config` |
| File overlap between PRs | `git diff --name-only origin/<base>...origin/<branch>` per branch, count files seen twice |

Report PRs in a table (issue, PR link, size, CI, state), then deviations, then merge order.

## 6. Merge order

- Order by overlap: the PR other branches build on goes first, small disjoint ones next,
  the one touching the most files last.
- **One go-ahead at a time.** Each orchestrator rebases at merge time, and two merging at
  once race. The user replies "go ahead" in that orchestrator's session and waits for its
  "merged and closed" report before the next.
- **To merge a whole wave, use the `merge-train` skill** instead of relaying go-aheads. It
  archives the orchestrators idle at their handoff and launches one merge coordinator,
  which merges the PRs one at a time and takes over step 7 (merge, close, clean up) for
  each.

## 7. Next wave

When PRs merge, re-run the triage against the new base: issues whose blockers are all
closed join the next wave. Confirm and launch as in steps 2–3. The new orchestrators branch
from the updated base, so `git fetch` and fast-forward the primary checkout first.

## Gotchas learned the hard way

- **Instructions that contradict the repo get resolved six different ways.** Telling
  orchestrators to commit a plan doc that `.gitignore` ignores produced commit-then-delete,
  never-commit and `git add -f`. Check every template instruction against the repo before
  launching, and say plainly what must never be committed.
- **`gh` usually acts as the PR author**, so approving is impossible. The go-ahead means
  merge, not approve.
- **Session slots are finite.** Only the user can free them. Cap live sub-sessions, archive
  immediately, and warn before a wave that would peak near the limit.
- **Merged work leaves worktrees behind** if an orchestrator never got its go-ahead. List
  stale ones in the audit; remove them only when the user says so.
- **Don't build in this session.** Even a small issue gets its own orchestrator, so this
  session's context stays about the backlog.
