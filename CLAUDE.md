# Feresa

Read `docs/brief.md` (what stands and the owner's standing rules) before changing anything, and `docs/progress.md` when you build, run, update or check.

`docs/decisions.md` holds what the owner decided, by topic. List its sections with `grep -n '^## ' docs/decisions.md` and read only the ones for your topic; pass subagents the section numbers they need. When a decision changes something, rewrite that topic's section to say what stands now (the owner's words and what was built, no history); add a section at the end only for a new topic.

Open work lives in GitHub issues, not in the docs. Sample pages (`docs/ui/`), specs and plans are working files: delete them in the change that builds them, once the decision is in `docs/decisions.md`.

## Testing without spending tokens

- Debug builds of the core run the fake `claude` (`target\debug\feresa-fake-claude.exe`), never Claude Code. Build it with `cargo build -p feresa-agents --bin feresa-fake-claude`. It answers `ok` to any message, and `count to N slowly` streams a turn with a question, a command and a background agent.
- **Important:** use the real Claude Code (`FERESA_CLAUDE_EXE=real`, or the ignored tests in `crates/agents/tests/claude_real.rs`) only for your own check, and only when it is truly needed: when the check is about how Claude Code itself behaves and the fake cannot answer it. Otherwise use the fake. Say in your report that you made a real run and why. Every real run costs the owner's tokens and leaves a session in their Claude Code history.
- Stay in the root, where `tools/`, `crates/` and `docs/` are, and run npm from there: `npm --prefix apps/desktop test` (`ci`, `run typecheck`, `test -- <file>`). `apps/desktop` has the only `package.json`. A plain `cd apps/desktop` keeps the shell there, and the next `node tools/...` fails; what needs that folder, such as `npx`, goes in brackets in Bash: `(cd apps/desktop && npx ...)`. The window's own tests (`npm test`, `npm run measure`) use the fake connection in `apps/desktop/src/client/fake.ts`; they need no core.

## Never touch the owner's running Feresa

- It runs from `D:\Apps\Dev\Feresa` (put there by `tools\install.ps1`) with its data in `%LOCALAPPDATA%\Feresa` and backups in `%LOCALAPPDATA%\Feresa Backups`. Never read, write or point anything there (`tools\update.ps1`, below, is the one way in), and never kill `feresa`, `feresa-core` or `feresa-helper` by name: only pids you started.
- In the main checkout, make debug builds only, apart from `tools\update.ps1` as below.
- Run the dev app only with `FERESA_DATA_DIR` and `FERESA_BACKUP_DIR` set to fresh folders under `%TEMP%`, plus `FERESA_NO_FOCUS=1`.

## Getting a change into main

Judge each change yourself. A big or risky one (a feature, core or protocol changes, many files) goes through a pull request: before pushing, have a fresh agent review it (a subagent that did not write it, given the diff rather than your conclusions) and fix what holds up, then push once, open the PR (`Fixes #n` for an issue), call `merge_when_passed` and end your turn: Feresa merges it when CI passes. A small, simple one (a few lines, a doc, a style tweak) goes straight to `main` with no PR. The `ship` skill (`.claude/skills/ship`) walks through every step from here to the staged build.

## Passing CI

**CI stays fast (the owner's rule).** When it fails, make the change pass; never slow CI down to get there: no going back to one plain `cargo test` job, no dropped shards or caches. Never skip a test to pass either.

**A test that fails at random is a bug to fix (the owner's choice, `docs/decisions.md` §2).** `tools/ci/wait.ps1`, which staging runs, runs failed jobs once more, and Feresa tells you of those that then passed; on a pull request it tells you what failed. Read their log and fix the cause, in the same change when it is small, or name the test in the report. Usually the test counts on a busy machine being quick: make it wait for the state it needs, not for a time.

CI enforces it:

- A Rust test may not call `sleep`: `node tools/ci/waits.mjs` (under a second) fails on it. Wait with `feresa_testing::until("what", || it_is_there).await`. Only where time itself is the point (nothing may happen, a limit runs out) use `feresa_testing::pause(time, "why a slow machine can't fail this")`, and never to give Feresa time to get something done.
- A new limit in the core of less than a minute on Git or another program takes `patience::at_most(secs)`, which gives tests six times as long: on a busy machine the real limit runs out with nothing wrong.
- A test in `crates/core/tests` takes its temp folder from `feresa_testing::tempdir()`, not from `tempfile`: a core that still runs keeps its database open, and only that one deletes the folder once it is closed.
- The Rust tests a pull request adds or edits run up to 20 times beside the other tests of their shard (the `repeat` jobs; also for a push straight to `main`), and one failure means do not merge: it is the test or the code that is wrong, so do not just run the job again.

A test that acts in the middle of a landing, an undo or a retry does it with `meanwhile` or `cut_off` (`crates/core/src/meanwhile.rs`), never from a second thread that has to hit the moment. The nightly run (`.github/workflows/nightly.yml`) repeats every Rust test on busy machines and blocks nothing: a failure there is such a bug too, and it opens an issue or adds to the open one.

CI runs the Rust tests through `tools/ci/rust-tests.mjs`, which splits them into shards and fails when a program it expects was not built or run. A plain `cargo test` passing here does not prove that, so when you add or rename a crate, a program or a test file, also run its shard: `node tools/ci/rust-tests.mjs crates` (`core` for `crates/core`; the names are in `SHARDS`).

- A new test file or crate is picked up by itself. One that starts the fake claude belongs in a shard with `fakeClaude: true`: add it to that shard's `claims`, or CI builds the fake a second time.
- A renamed or deleted test file that a shard names must be changed there too. A new shard must also go into `rust-shards` in `.github/workflows/ci.yml`.
- A program (`[[bin]]`) whose `required-features` are off is left out by the script, which says so in its log. A test file like that fails, as it would never run.
- The Rust tests run below normal Windows priority on GitHub, as what a chat starts does everywhere: beside tests at normal it gets no CPU until they end. Only the core's window tests (`programs::`) and the `terminals` shards run at normal, as what they start does in the app. So a test that looks at a priority sets it itself.
- Commit `Cargo.lock` with every dependency change: CI builds with `--locked`.
- New dependencies make a pull request's CI slower (several minutes more) until it is merged, since only `main` writes the caches. That is no fault to fix.

## Build every finished change for the owner

The iPhone app is installed by Feresa too, after a merge that changed it: it finds `python scripts/mac.py phone` by the line in that script which names what the app is built from, so keep that line true. `merge_when_passed` says so in its answer. Install it yourself only when that answer does not.

After each merge into `main` Feresa runs this project's command, which fast-forwards the main checkout (`D:\Repos\Apps\Feresa`) to `origin/main` and runs `tools\update.ps1 -AfterCI` there. Do not run either yourself; call `merge_when_passed` after a push straight to `main` too, which starts it. It builds while CI runs and stages only once CI has passed on that commit. It only stages the release in `%LOCALAPPDATA%\Feresa\update` and must not touch the owner's current work: never press Update for them, quit Feresa or stop its programs. Say in the report that it will be staged and whether it will go in by itself or wait for that click (`docs/progress.md`, "Updating": an update that stops nothing goes in by itself, one with a new core too; one that restarts the core waits for the owner's click on Update).
