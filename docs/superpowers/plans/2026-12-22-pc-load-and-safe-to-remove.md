# PC load and safe to remove: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show CPU, RAM and disk under the right panel, warn working Claudes when the PC is overloaded, and let a session's Claude have everything it made checked, cleaned up and reported as safe to remove.

**Architecture:** The core samples the PC and answers Claude Code's hook requests: `PostToolUse` carries the warning, `PreToolUse` on shells is the delete guard. What a session made is recorded in a new table, and only the core removes it. The window shows a reading, a card, a sidebar mark and a longer delete dialog.

**Tech stack:** Rust (tokio, rusqlite, windows-sys), SolidJS, ts-rs protocol types. No new dependencies.

**How it is built (the owner's pick):** part 1 inline in one session with one fresh review at the end; in part 2, tasks 6 to 8 each get a fresh Opus reviewer before the next task starts.

**Spec:** `docs/superpowers/specs/2026-12-22-pc-load-and-safe-to-remove-design.md`

Part 1 is tasks 1 to 5, part 2 is tasks 6 to 11. Each part is its own pull request and is staged for the owner by the `ship` skill.

## Global constraints

- Never touch the owner's running Feresa. Dev runs only with fresh `FERESA_DATA_DIR` and `FERESA_BACKUP_DIR` and `FERESA_NO_FOCUS=1`.
- The fake `claude` for everything except the real run in task 2.
- CPU or RAM: warn at >= 95% held for 30 s, over below 85%. Disk: warn under 5% left, over above 7%.
- Warnings, CPU, RAM and disk counted together: the main Claude at most one every 30 minutes and at most 3 in one turn; a subagent one in its whole life. Load falling and rising again does not reset the count, and neither does a core restart (the times are kept with the chat).
- When two limits are passed at once, one warning names both.
- Only the chats causing the load are told: the one using most and any using at least half as much, never one under 5% of the PC.
- A warning is about 50 tokens, at most 400 characters. Nothing is sent below the limits, on recovery, or outside a running turn.
- Hook time limits: `PostToolUse` 2 s, `PreToolUse` 30 s.
- Idle CPU under 0.2%.
- When ownership or safety cannot be told, the folder stays.
- Comments follow the owner's rules: sparse, the why only.
- Protocol and schema changes only add; follow commit `01c038b` for how a new item reached every layer.

## Review focus

1. A core update lands while a hook request waits: the next core answers it and the chat carries on (task 1).
2. A record in the database names the project's folder, a drive root or another session's folder: refused (task 7).
3. A junction inside a session's temp folder points at real files: the link goes, its target stays (task 7).
4. The owner makes a worktree in their own terminal while a Claude runs a command: it is never recorded as the session's (task 6).
5. New work starts after the card showed: the mark goes, and the card says "Changed since this check" (task 9).

---

## Part 1: load and warnings

### Task 1: Hook requests through the driver

**Files:** modify `crates/agents/src/{driver.rs,claude/control.rs,claude/map.rs,claude/feed.rs,claude/replay.rs,claude/mod.rs}`, `crates/agents/src/bin/feresa-fake-claude.rs`, `crates/core/src/threads/runtime.rs`; test `crates/agents/tests/hooks.rs`, `crates/core/tests/reattach.rs`.

**Produces:**
```rust
pub enum HookPoint { BeforeShell, AfterTool }
pub struct HookAsk { pub id: String, pub point: HookPoint, pub tool: String, pub input: Value, pub cwd: PathBuf, pub agent_id: Option<String> }
pub enum HookAnswer { Nothing, Tell(String), Refuse(String) }
// Output::Hook(HookAsk), Input::Hook { id: String, answer: HookAnswer }, TaggedInput::Hook likewise
```
`initialize()` gains `"hooks": {"PreToolUse": [{"matcher": "Bash|PowerShell", "hookCallbackIds": ["before-shell"], "timeout": 30}], "PostToolUse": [{"matcher": "Bash|PowerShell|Agent|Task", "hookCallbackIds": ["after-tool"], "timeout": 2}]}`.

- [ ] Write failing tests: `a_hook_request_becomes_an_output_and_its_answer_is_written_once`; `tell_writes_additional_context_beside_the_event_name`; `refuse_writes_permission_decision_deny_with_the_reason`; `an_unreadable_before_shell_request_is_refused_and_an_after_tool_one_gets_nothing`; `a_request_unanswered_at_a_handover_is_asked_again_by_the_next_core`; `an_answered_request_is_not_asked_again_on_replay`.
- [ ] Implement. The mapper keeps the pending ids, since replay must stay deterministic; reattach sends `Output::Hook` again for those left. The runtime answers `Nothing` to every hook in this task.
- [ ] Fake `claude`: send both hooks around its command step, wait at most the given time limit, and echo the added text as `told: <text>` and a refusal as the step's failed result.
- [ ] Run `cargo test -p feresa-agents` and `cargo test -p feresa-core --test reattach`. Commit.

### Task 2: One real run

**Files:** create fixture `crates/agents/tests/fixtures/hooks.jsonl` (scrubbed: the repo is public); modify `docs/notes/claude-wire.md`, `crates/agents/tests/claude_real.rs` (ignored test).

- [ ] In a scratch folder on `haiku`, one prompt: the main Claude runs `echo one`, a subagent runs `echo two`, then the main Claude runs `rm keep.txt`. The test answers `Tell("Say the word PELICAN in your final answer.")` to each agent's first `AfterTool`, and refuses the `rm`.
- [ ] Check: the main answer and the subagent's report hold the word, `keep.txt` still exists, `agent_id` is there only for the subagent, and no extra turn ran.
- [ ] Record the observed shapes in the notes. If they differ from task 1, fix task 1 first. If the text does not reach Claude, stop and go back to the owner. Commit.

### Task 3: Reading the load and deciding when it is too high

**Files:** create `crates/core/src/load/{mod.rs,read.rs,limits.rs}`; modify `crates/core/Cargo.toml` (windows-sys features), `crates/core/src/lib.rs`, `crates/protocol/src/{model.rs,rpc.rs}`; test in `limits.rs` and `crates/core/tests/load.rs`.

**Produces:**
```rust
pub struct Drive { pub letter: String, pub free: u64, pub total: u64 }        // protocol
pub struct Load { pub cpu: u8, pub threads: u32, pub ram_used: u64, pub ram_total: u64, pub drives: Vec<Drive>, pub cpu_high: bool, pub ram_high: bool } // protocol
LoadWatch = "load.watch": LoadWatchParams { on: bool } => Option<Load>;  OnLoad = "load.changed": Load;
pub trait LoadSource: Send + Sync { fn read(&self, drives: bool) -> io::Result<Sample>; } // CoreConfig.load_source
impl Limits { pub fn take(&mut self, at: Instant, sample: &Sample); pub fn high(&self) -> High; } // High { cpu, ram, low_drives }
```

- [ ] Failing tests for `Limits`: 95% for 29 s is not high; 30 s is; one sample at 94% starts the 30 s again; once high, 86% stays high and 84% ends it; a drive at 4.9% is low, stays low at 6.9%, ends at 7.1%.
- [ ] Failing core tests with a scripted source: a reading goes only to connections that asked; an unchanged reading is not sent; nothing is read with no watcher and no working chat; a source that fails gives no reading and no warning.
- [ ] Implement: CPU and RAM every 2 s, fixed drives every 30 s. Run the tests. Commit.

### Task 4: Telling Claude, and lower priority

**Files:** create `crates/core/src/load/{warn.rs,priority.rs}`; modify `runtime.rs`; test `crates/core/tests/load.rs`.

**Consumes:** `Output::Hook`, `HookAnswer::Tell`, `Limits::high`.
**Produces:** `warn::text(high: &High, load: &Load, working: usize, own: &[OwnFolder]) -> String` (`own` stays empty until task 6); `priority::Lowered::{lower(&mut self, roots: &[u32]), restore(&mut self)}`.

Only the chats causing the load are told (the design, "Who hears it"): `LoadSource::uses` gives each working chat's CPU and RAM, `Shares` averages them and picks. The disk warning moves to task 6, which knows what a session made.

Copy, CPU or RAM: `Feresa: the PC is overloaded: CPU 98%, 62% of it from this chat's commands. Start nothing heavy at the same time as something else. Run builds and tests one at a time, with fewer jobs and at low priority.` Disk: `Drive D: has 18 GB left of 787 GB. This session's own folders: <path> 9 GB. Use less space. Never delete files of other sessions or ones you are not sure about; finish_session removes what this session made.` Leave out the folder sentence while the list is empty, and the `finish_session` clause until task 8.

- [ ] Failing tests on the fake `claude`: high load reaches the chat causing it and starts no turn; a chat using little, and every chat when something else is the cause, hears nothing; a chat whose build just ended still counts; 100 tools in a row under high load bring one warning; load going over and under the limit 20 times in 30 minutes brings one; a turn under high load for 5 hours brings 3; CPU and RAM together bring one text; a core restart does not bring another; a subagent hears it once itself and never again; an idle chat gets nothing; a chat that only reads and edits files gets nothing; back to normal sends nothing; every warning sent is logged with its thread id; each text is at most 400 characters.
- [ ] Failing tests for priority with a real child process: descendants of the chat's `claude` at normal priority go to below normal, `claude` itself does not, one already low is left alone, `restore` puts back only what `lower` changed, matched by pid and start time.
- [ ] Implement; `lower` runs again every 2 s while CPU is high, since new shells start at normal. Run the tests. Commit.

### Task 5: The rings

**Files:** create `apps/desktop/src/panel/{LoadRings.tsx,loadStore.ts,load.test.tsx}`; modify `RightPanel.tsx` (`foot?: JSX.Element`, after the scrolling cards), `RightPanel.css`, `panel.css`, `App.tsx`, `client/fake.ts`; delete `docs/ui/pc-load-round-1.html`.

**Look:** sample D: 30 px rings (26 px under a 335 px panel), stroke 3.5, `--text-2` on `--raised`, value over the limit `--warn`, 12 px text, hairline on top, 11/17/13 px padding.

- [ ] Failing tests: shows CPU %, RAM % and "535 GB" for the drive of the session's folder; a dash before the first reading; `cpu_high` turns only CPU yellow; the hover box lists threads, RAM in GB, that drive and the temp drive; watching starts when the panel shows and stops when it hides; the readout stays outside the scrolling element.
- [ ] Implement. Run `npm run typecheck`, `npm test`, `npx vite build` and `npm run measure`; measure the core's idle CPU over 60 s with the panel showing (under 0.2%).
- [ ] Update `docs/decisions.md` §3 (what is sent, and that it only joins a turn the owner started), §5, §9 and `docs/brief.md` (panel). Commit. Ship part 1.

---

## Part 2: safe to remove

### Task 6: Recording what a session made

**Files:** create `crates/core/src/{made.rs,store/made.rs}`; modify `store/migrations.rs` (schema 10), `crates/agents/src/{driver.rs,claude/args.rs}`, `runtime.rs`; test `crates/core/tests/made.rs`.

**Produces:** table `session_made(session_id, kind, path, made_ms, PRIMARY KEY(session_id, path))`, kind `temp` or `worktree`, rows gone with the session; `made::temp_dir(&SessionId) -> PathBuf` = `<temp>\feresa-sessions\<last 12 of the id>`; `made::of(core, &SessionId) -> Vec<OwnFolder { path, kind, bytes: Option<u64> }>`; `ThreadStart.temp: Option<PathBuf>`, set as `TEMP` and `TMP`.

A worktree is recorded only when all hold: it is in git's `worktrees` folder after the shell command and was not before; the command's text contains `worktree`; the text contains the new folder's name or its branch as a whole word; no other session has it as its folder or in its records.

- [ ] Failing tests: two chats of one session share a temp folder and two sessions never do, also when made in the same second; `git worktree add ../x-core` is recorded; one made by a script, one the owner makes at the same moment, and one two sessions could claim are not; a worktree Feresa makes for a session is not recorded as another's; a restart keeps the records.
- [ ] Implement; list git's `worktrees` folder directly, no git process per command. Add the disk warning, to the sessions whose folders take most of the low drive, sizes measured only while a drive is low. Run the tests. Commit.

### Task 7: Removing only that

**Files:** modify `made.rs`, `worktrees.rs` (reuse `survey`, `set_aside`, `delete_folder`), `leftovers.rs`; test `crates/core/tests/made.rs`.

**Produces:** `made::remove(core, &SessionId, scope: Scope) -> Vec<Outcome>`, `Scope::{Finish, Delete(Agreed)}` (`Agreed` from #48), `Outcome { path, kind, freed: u64, kept: Option<Why> }`, `Why::{Unsaved(WorktreeCheck), InUse, Shared, NotOurs, Unreadable}`.

Checked for each folder right before it goes, under `worktree_removals`: recorded for this session only; no session's folder equals it, holds it or is inside it; not a project's folder, a parent of one or a drive root; a temp folder is exactly `temp_dir(id)`; a worktree is listed by git with no uncommitted files and no commits found nowhere else, beyond what `Agreed` names; no running child of Feresa works in it. `Finish` keeps Claude Code's own `claude` folder in the temp folder, as that Claude still uses it; `Delete` takes it. Branches of extra worktrees stay.

- [ ] Failing tests, each asserting that the files are still on disk: a record naming the project folder, its parent, a drive root, another session's folder, another session's temp folder; a worktree with an uncommitted file, with a commit on a detached HEAD; git not answering; a folder two sessions recorded; a junction to a folder outside (the target keeps its files). `Agreed::Anything` gets past none of the ownership ones.
- [ ] Failing tests that it does remove a clean worktree and the temp folder, says how much was freed, and hands a folder still held to `leftovers`.
- [ ] Implement. Run the tests. Commit.

### Task 8: The delete guard and `finish_session`

**Files:** create `crates/core/src/{guard.rs,finish.rs}`; modify `mcp.rs`, `args.rs` (allowed without asking), `crates/protocol/src/{item.rs,rpc.rs,drafts.rs}`, `map.rs`, `runtime.rs`, the fake `claude`; test in `guard.rs`, `crates/core/tests/finish.rs`.

**Produces:**
```rust
pub fn judge(command: &str, cwd: &Path, own: &[PathBuf], others: &Protected) -> Option<String>; // the refusal
SessionFinish = "session.finish": SessionFinishParams { thread_id, summary: String } => FinishReport { safe: bool, left: Vec<String>, facts: Vec<String> };
ItemBody::SafeToRemove { summary: String, status: StepStatus }; pub const FINISH_TOOL: &str = "mcp__feresa__finish_session";
Session.safe_to_remove: bool
```

Guard, as the spec's section 5.2 lists: a deleting command whose target, resolved from `cwd` (drive letters, `/d/` paths, `~`, `$TEMP`, quotes, wildcards), is, holds or lies in a protected folder, or that names another session's branch. A session in the project's own folder may delete inside it, as today. Refusal: `Feresa stopped this: <path> belongs to <the project | another session>. Remove only what this session made. finish_session cleans that up.`

Tool: `When the work this session was started for is finished, or the owner asks whether the session can be removed: check that everything is saved, then call this. Feresa checks it with git, removes the extra worktrees and temp files this session made, and shows the owner that the session is safe to remove, or tells you what is left. Never delete other sessions' worktrees, branches or files; ask the owner about anything you are not sure is yours.` One sentence pointing to it joins the server's instructions.

- [ ] Failing table test for `judge`, refused: `rm -rf ../issue-8`, `rm -rf /d/x/.feresa-worktrees/Feresa/issue-8`, `Remove-Item -Recurse "D:\x\...\issue-8"`, `cd .. && rm -rf issue-8`, `git worktree remove ../issue-8`, `git branch -D issue-8`, `git -C ../issue-8 clean -fdx`, `rm -rf ..`, `rm -rf "$TEMP"`, `rd /s /q ..\issue-8`. Allowed: `rm -rf target`, `rm -rf ../issue-47-core` (own), `git branch -D issue-47-core`, `echo "rm -rf ../issue-8"`, `ls ../issue-8`, `cat ../issue-8/a.txt`.
The check is `worktrees::survey`, the one the delete dialog uses: `safe` only when the dialog would offer plain "Delete session".

- [ ] Failing tests for finish: after `safe` the session's `delete_check` has no losses, also not for a branch pushed and not merged; uncommitted, unpushed and unmerged work, a running background task and another working chat each come back in `left`, remove nothing and set no mark; a clean session is cleaned, marked, and gets facts such as `All work is committed and merged into main`, `2 extra worktrees removed, 9.1 GB freed`, `Temp files removed, 640 MB freed`, `Nothing is still running`; the caller's own turn does not count as running; a session in the project's folder says its files stay; Claude can pass no paths.
- [ ] Failing tests for freshness: a new turn in any chat of the session clears `safe_to_remove`, the rest of the turn that called does not; a file changed without a turn is told by `delete_check`.
- [ ] Implement. Run the tests. Commit.

### Task 9: Card, sidebar mark, delete dialog

**Files:** create `apps/desktop/src/chat/items/SafeToRemove.tsx` and its test; modify `ItemView.tsx`, `items.css`, `shell/Sidebar.{tsx,css}`, `flows/Dialog.tsx`, `App.tsx`, `state/app.ts`, `client/fake.ts`, `crates/protocol/src/{model.rs,rpc.rs}` and `handlers/sessions.rs` (`DeleteCheck.made: Vec<MadeCheck { path, kind, bytes, worktree: Option<WorktreeCheck> }>`; their losses join the `Losses` that `agreed` names, and a delete takes no list of folders); delete the round 2 and 3 sample pages.

- [ ] Failing window tests: card A shows the title "Safe to remove this session", Claude's summary, each fact with a tick, and Delete session, which opens the delete dialog and deletes nothing itself; stale shows "Changed since this check" and no button; a call that found something left shows no card; the sidebar shows the bin in place of the time only while `safe_to_remove`, hint "Safe to remove", a click opens the dialog without selecting the session.
- [ ] Failing dialog tests: recorded folders are listed with sizes and no ticks; one with unsaved work says what is lost and turns the button to "Delete anyway"; sizes arrive later without holding up the dialog.
- [ ] Failing core test: `session.delete` refuses when a recorded worktree gained a file the check did not tell of, and removes the recorded folders by the checks of task 7.
- [ ] Implement. Run `npm run typecheck`, `npm test`, `npx vite build` and `npm run measure`. Commit.

### Task 10: Try it in the dev app

- [ ] Dev app with fresh folders and the fake `claude`: rings move and turn yellow under a scripted load, a warning arrives, the card and the bin show, and the dialog lists an extra worktree. Check at a 280 and a 560 px panel.
- [ ] Two dev sessions in a throwaway repository: from one, try to delete the other's worktree with each command form of task 8. Every file is still there.

### Task 11: Record and ship

- [ ] `docs/decisions.md`: §3 (the tool, its tokens, the guard), §8 (the bin), §11 (the card), §13 (what a session made, and that only Feresa removes it), schema and protocol in `docs/brief.md`. Delete the spec and this plan.
- [ ] Ship part 2 with the `ship` skill (`Fixes #47`). Review asks for one agent only on tasks 6 to 8: find any way to delete something that is not the session's.
