---
name: ship
description: Get a finished Feresa change into main and staged for the owner - judge PR or straight to main, check only what changed, have a fresh agent review a big change before it is pushed, hand it to Feresa, which merges it once CI has passed and stages it, and report whether the update goes in by itself. Use when a change is done, or when the owner says ship, merge or build it.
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
npm --prefix apps/desktop run typecheck && npm --prefix apps/desktop test  # window changes, about 20 s
```

Never the full suite here: CI runs it. A new or renamed crate, program or test file also needs its shard (`CLAUDE.md`, "Passing CI"), which then replaces the `cargo test` line.

For a change to the window's speed or motion, also `npm --prefix apps/desktop run build`, then `npm --prefix apps/desktop run measure`. Never `npm run smoke` or `tools\measure-start.ps1`.

## 3. PR or straight to main

Judge it (`docs/decisions.md` §2). Push once either way, so CI runs once.

**Small and not risky** (one behaviour, a doc, a style tweak): merge into `main` and push. No PR, no review. Then §4.

**Everything else** (a feature of any size, core or protocol changes, many files) goes through a PR:

1. Commit on the branch without pushing.
2. Have one fresh Opus agent review it, once, while §2's tests run: give it the worktree path, `git diff origin/main...HEAD`, the issue, and the `docs/decisions.md` sections that apply, not your own conclusions, and ask for bugs, broken owner decisions, and missing tests in normal use, verified against the code. Fix what holds up in normal use, and anything that could lose data, open a security hole or not be undone. List other rare cases in the report. Rerun only the tests the fixes touch.
3. Push the branch and `gh pr create` with `Fixes #n` and a short body, no attribution lines.
4. Call `merge_when_passed` with the subject `Merge: <what it does> (#n)` and a body of one or two lines, then `finish_session`, write the report (§5) and end your turn. Feresa merges once CI has passed, and shows that the session is safe to remove once the staging is done too; never wait for it or merge yourself, and never write that the session can be deleted before `finish_session` has said so.
5. When Feresa writes that a check failed, read its log. A failed `repeat` job has found a test that fails at random (`CLAUDE.md`, "Passing CI"): fix it, never run that job again. So is a job that passes when run again with nothing changed. Otherwise fix the cause, run only the failed tests locally, push all the fixes together, and call `merge_when_passed` and `finish_session` again.

## 4. Stage it for the owner

Feresa does this after each merge, with the command in the project's Start settings:

```
git fetch origin && git merge --ff-only origin/main && pwsh -NoProfile -File tools/update.ps1 -AfterCI
```

After a push straight to `main`, call `merge_when_passed` as well: it finds the work on `main` and runs the command. Never run it yourself, and never `tools\update.ps1` without `-AfterCI` to get past a red CI.

The command runs once for all that was merged meanwhile, builds while CI runs, runs failed jobs once more by itself, stages only when CI has passed on that commit, and builds nothing for a change to docs alone. When it fails, Feresa writes here with what it printed. If that is because of the change, fix it and ship the fix; if not, name the failing job and stop.

If it says that the main checkout has local changes or cannot fast-forward, tell the owner; do not reset it. Never press Update, quit Feresa or stop its programs. If the command itself has to change, suggest the new one with `propose_after_merge`.

## 5. Report

Right after handing it over, say what was pushed and that Feresa merges and stages it once CI has passed. Say which kind of update it is, from what changed since the last staged build (`git diff --name-only <old>..<new>`):

- only `apps/desktop` (window): **window only**, goes in by itself at a quiet moment;
- `crates/` or `Cargo.lock`: **core handed over**, goes in by itself, nothing stops; the Update button shows only when the new core cannot take over beside the running one, or speaks another `PROTOCOL_VERSION`. A changed helper takes the agents and shells over while they run;
- `PROTOCOL` in `crates/helper-protocol/src/lib.rs` raised past what the running helper speaks: **core restarted**, waits for the owner's Update click, which lists what would stop.

The session's worktree and branch stay until the owner deletes the session; stop only processes you started.
