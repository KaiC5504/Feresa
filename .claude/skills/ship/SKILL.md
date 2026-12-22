---
name: ship
description: Get a finished Feresa change into main and staged for the owner - judge PR or straight to main, run the checks, have a fresh agent review a big change before it is pushed, merge, fast-forward the main checkout, run tools\update.ps1, and report whether the update goes in by itself. Use when a change is done, or when the owner says ship, merge or build it.
---

# Ship a Feresa change

Follow `CLAUDE.md` throughout: never touch the owner's running Feresa, real Claude Code only when truly needed, subagents on Opus only.

## 1. Tidy the change

- Delete the working files the change built from: its sample pages in `docs/ui/`, specs and plans.
- Record the owner's decision in `docs/decisions.md`: rewrite the topic's section to say what stands now (the owner's words and what was built), or add a section at the end for a new topic. Update `docs/brief.md` if a standing rule or the look changed.
- Close or update the GitHub issues the change settles (`Fixes #n` in the PR or commit does it on merge).

## 2. Run the checks

From the worktree, all must pass:

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop && npm run typecheck && npm test
```

For a change to the window's speed or motion, also `npx vite build` then `npm run measure`. Never `npm run smoke` or `tools\measure-start.ps1`.

## 3. PR or straight to main

Judge it (`docs/decisions.md` §2):

- **Big or risky** (a feature, core or protocol changes, many files): review first and push once, so CI runs once.
  1. Commit on the branch without pushing. Have one fresh Opus agent review it: give it the worktree path, `git diff origin/main...HEAD`, the issue, and the `docs/decisions.md` sections that apply, not your own conclusions, and ask for bugs, broken owner decisions, and missing tests, verified against the code.
  2. Fix what holds up in normal use, and anything that could lose data, open a security hole or not be undone. List other rare cases in the report. Rerun only the checks the fixes touch. Get the fixes reviewed again only if they are large.
  3. Push the branch and `gh pr create` with `Fixes #n` and a short body, no attribution lines. Watch CI once, in the background (`gh pr checks --watch`); it stops at once with "no checks reported" until GitHub has started them, so begin when they show. If CI fails, read the log, fix the cause, run the failed job's checks locally (a Rust shard: `node tools/ci/rust-tests.mjs <shard>`), and push all the fixes together. Get a large CI fix reviewed before the merge.
  4. When CI passes, merge with `gh pr merge --merge --subject "Merge: <what it does> (#n)" --body "<one or two lines>"` (a hook refuses a merge without its own message).
- **Small** (a few lines, a doc, a style tweak): merge into `main` and push.

## 4. Stage it for the owner

```
cd D:\Repos\Apps\Feresa
git fetch && git merge --ff-only origin/main
pwsh -File tools\update.ps1
```

If the main checkout has local changes or cannot fast-forward, stop and tell the owner; do not reset it. Never press Update, quit Feresa or stop its programs.

## 5. Report

Say what was merged (PR or commit), that it is staged, and which kind of update it is, from what changed since the last staged build (`git diff --name-only <old>..<new>`):

- only `apps/desktop` (window): **window only**, goes in by itself at a quiet moment;
- `crates/` or `Cargo.lock`: **core handed over**, goes in by itself, nothing stops (a changed helper program is swapped in and used from the next time a helper starts);
- `PROTOCOL` in `crates/helper-protocol/src/lib.rs` raised past what the running helper speaks: **core restarted**, waits for the owner's Update click, which lists what would stop.

Then remove the worktree and branch if the work is finished, stopping only processes you started.
