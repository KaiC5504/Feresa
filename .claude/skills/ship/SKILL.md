---
name: ship
description: Get a finished Feresa change into main and staged for the owner - judge PR or straight to main, check only what changed, have a fresh agent review a big change before it is pushed, merge once CI has passed, fast-forward the main checkout, run tools\update.ps1, and report whether the update goes in by itself. Use when a change is done, or when the owner says ship, merge or build it.
---

# Ship a Feresa change

Follow `CLAUDE.md` throughout: never touch the owner's running Feresa, real Claude Code only when truly needed, subagents on Opus only.

## 1. Tidy the change

- Delete the working files the change built from: its sample pages in `docs/ui/`, specs and plans.
- Record the owner's decision in `docs/decisions.md`: rewrite the topic's section to say what stands now (the owner's words and what was built), or add a section at the end for a new topic. Update `docs/brief.md` if a standing rule or the look changed.
- Close or update the GitHub issues the change settles (`Fixes #n` in the PR or commit does it on merge).

## 2. Check what changed, once

Only the lines that fit the change. Skip any that already passed on this code:

```
cargo fmt --all
cargo clippy -p <crate> --all-targets -- -D warnings  # -p for each crate changed or using it
cargo test -p <crate> --test <file> -- <test names>   # --lib for tests in src
node tools/ci/waits.mjs                               # Rust tests changed: none may sleep by itself
(cd apps/desktop && npm run typecheck && npm test)    # window changes, about 20 s
```

Never the full suite here: CI runs it. A new or renamed crate, program or test file also needs its shard (`CLAUDE.md`, "Passing CI"), which then replaces the `cargo test` line.

For a change to the window's speed or motion, also `npx vite build` then `npm run measure`. Never `npm run smoke` or `tools\measure-start.ps1`.

## 3. PR or straight to main

Judge it (`docs/decisions.md` §2). Push once either way, so CI runs once.

**Small and not risky** (one behaviour, a doc, a style tweak): merge into `main` and push. No PR, no review.

**Everything else** (a feature of any size, core or protocol changes, many files) goes through a PR:

1. Commit on the branch without pushing.
2. Have one fresh Opus agent review it, once, while §2's tests run: give it the worktree path, `git diff origin/main...HEAD`, the issue, and the `docs/decisions.md` sections that apply, not your own conclusions, and ask for bugs, broken owner decisions, and missing tests in normal use, verified against the code. Fix what holds up in normal use, and anything that could lose data, open a security hole or not be undone. List other rare cases in the report. Rerun only the tests the fixes touch.
3. Push the branch and `gh pr create` with `Fixes #n` and a short body, no attribution lines.
4. Wait for CI once, in the background: `pwsh -NoProfile -File tools\ci\wait.ps1 -Commit (git rev-parse HEAD)` (not when only docs changed: those have no CI run). It runs failed jobs once more by itself and names those that then passed: a test that fails at random (`CLAUDE.md`, "Passing CI"). It stops at a failed `repeat` job, which has found just that: fix it, never run that job again. If CI fails twice, read the log, fix the cause, run only the failed tests locally, and push all the fixes together.
5. Only once CI has passed, merge: `gh pr merge --merge --subject "Merge: <what it does> (#n)" --body "<one or two lines>"` (a hook refuses a merge without its own message). Never with `--auto`: GitHub holds nothing back, so it merges at once, before CI has run.

## 4. Stage it for the owner

A docs-only change has nothing to stage. Otherwise bring the main checkout up to date, then start the last line in the background (`run_in_background`) and go on to the report at once:

```
cd D:\Repos\Apps\Feresa
git fetch && git merge --ff-only origin/main
pwsh -NoProfile -File tools\update.ps1 -AfterCI
```

It builds while CI runs, runs failed jobs once more by itself, and stages only when CI has passed on that commit. Never run it without `-AfterCI` to get past a red CI. When it ends, tell the owner in one line. If it failed because of the change, fix that and push again; if not, name the failing job and stop.

If the main checkout has local changes or cannot fast-forward, stop and tell the owner; do not reset it. Never press Update, quit Feresa or stop its programs.

## 5. Report

Right after the push, say what was pushed and that CI is still running. A PR still has to be merged and staged (§3.5, §4) when its CI passes: do that then, and add one line. Say which kind of update it is, from what changed since the last staged build (`git diff --name-only <old>..<new>`):

- only `apps/desktop` (window): **window only**, goes in by itself at a quiet moment;
- `crates/` or `Cargo.lock`: **core handed over**, goes in by itself, nothing stops; the Update button shows only when the new core cannot take over beside the running one, or speaks another `PROTOCOL_VERSION`. A changed helper takes the agents and shells over while they run;
- `PROTOCOL` in `crates/helper-protocol/src/lib.rs` raised past what the running helper speaks: **core restarted**, waits for the owner's Update click, which lists what would stop.

Once merged, remove the worktree and branch if the work is finished, stopping only processes you started.
