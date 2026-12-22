# PC load, warnings to Claude, and "safe to remove" (#47)

## Why

Many sessions at once take the CPU to 100% and the PC becomes unusable. The owner's only fix is telling each Claude by hand. Worktrees and temp files also pile up: a session can make several worktrees Feresa knows nothing about, and before removing a session the owner has to ask its Claude again whether everything is saved.

## Goals

1. The owner always sees CPU, RAM and disk.
2. A working Claude hears that the PC is overloaded, by itself, for almost no usage.
3. Each session's Claude is responsible for everything the session made: it checks it, cleans it up and says when the session is safe to remove.

Not goals: a process list, history of the load, warnings for other machines, cleaning up what sessions made before this change by guessing.

Must never happen: deleting something another session or the owner made; a warning that starts a turn, wakes an idle chat or is written as the owner; "safe to remove" shown when work would be lost.

## Decided by the owner

- **Readout**: rings (sample D), at the very bottom of the right panel, outside the scrolling cards.
- **When Claudes are warned**: nothing is shown. "I just need to see the number of CPU goes down. Dont need tell me just make sure it does tell the claude".
- **Automatic sending** must be allowed by Anthropic and stay on the subscription.
- **End of a session**: "everything from that session is responsible by that session's claude and it should check them everything is safe to be removed. And by the end of their session They should report something like I have checked everything made by me and Its safe to remove this session now". The card is sample A of round 2, with every point that was checked.
- **Sidebar**: a small mark in place of the time, not a tick, "because it can means something else". The bin (round 3, A): hover says "Safe to remove", a click opens the delete dialog.
- **Only its own things**: "Very make sure that claude from that session does not remove things that doesnt belong to it. Its important because do not want accident."

Taken from the proposals, not objected to: disk as space left; yellow when too high.

## Approaches

**Reaching a running Claude**
- *A hook answer (recommended).* Feresa registers a `PostToolUse` hook when it starts Claude Code and adds the warning beside a tool's result. Joins the running turn, never starts one, documented for "the current state of your environment". Reaches Claude only when a tool ends.
- *A follow-up message.* Already proven, but it is written as the owner and becomes a turn of its own when no tool is running.
- *A tool Claude asks for the load.* Costs usage all the time, and the issue rules out polling.

**Knowing what a session made**
- *Record it as it happens (recommended).* A temp folder per session, and new worktrees noticed after the session's own commands.
- *Ask Claude at the end.* Its memory is gone after compaction, and it can name something that is not its own.
- *Guess from names.* `issue-37-core` looks like issue 37's, but a guess must never delete anything.

**Saying it is safe**
- *A tool that Feresa checks (recommended).* Claude calls `finish_session`; Feresa checks with git itself and either lists what is left or shows the card.
- *Claude just writes it.* No proof behind the words, which is what the owner has to double check today.

## Design

### 1. Reading the load
The core reads CPU, RAM and the drives from Windows (`GetSystemTimes`, `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`): CPU and RAM every 2 s, drives every 30 s, only while a chat works or a window shows the panel. It sends a reading only to windows showing the panel, and only when a shown number changed. Idle CPU stays under 0.2%.

### 2. The readout
Three rings with label and value: CPU %, RAM %, space left on the drive the session's folder is on. Hover shows CPU threads, RAM in GB, and that drive and the temp drive. Grey; a value past its limit is yellow. No reading yet shows a dash.

### 3. The warning
- **Limits**: CPU or RAM at 95% or more for 30 s, over again below 85%. Disk: under 5% left on the session's drive or the temp drive, over again above 7%.
- **Delivery**: when a shell command or an agent call ends in a working chat and a limit is passed at that moment (reading and editing files load nothing, so they never bring a warning), the hook answers with the warning. Otherwise it answers with nothing. The owner: "Make sure that this wont keep sending those reports to claude making it overload with usage/context". So the main Claude hears it at most once every 30 minutes and at most 3 times in one turn, CPU, RAM and disk counted together; a subagent hears it once in its whole life. Load going up and down around the limit does not start the count again.
- **Who hears it**: only the chats causing it. The owner: "others that isnt using much maybe shouldnt be informed since its not their business". Feresa adds up what each chat's processes use, averaged over about 20 s so a build that just ended still counts. Told are the chat using most and any using at least half as much, and never one under 5% of the PC. When the load comes from something else, nobody is told. Main Claude and subagents run in one process, so within such a chat it is whoever's command just ended. For disk it is the size of what the session made, so the disk warning comes with part 2.
- **Words**: about 50 tokens: the load, and how much of it this chat's commands use. The disk one names this session's own folders and sizes.
- **Back to normal**: not told.
- **Safety**: the hook has a 2 s limit, after which Claude Code carries on, so a chat never waits on a core that is updating.
- **Not reached**: a Claude only writing text, and a command already running.

### 4. What a session made
- **Temp**: each session's Claudes start with `TEMP` and `TMP` (and Claude Code's own `CLAUDE_CODE_TMPDIR`) set to a folder of the session's own under the usual temp folder. Everything that lands there is the session's.
- **Worktrees**: after a command of the session that adds a worktree, Feresa compares git's worktree list with the one before and records the new ones. When two sessions were adding worktrees at the same time and it cannot tell whose one is, it belongs to neither.
- Recorded in the database. A folder used by another session, the project's own folder, and anything not recorded are never offered or removed.

### 5. Removing only what is the session's own
Three separate protections, so one mistake is not enough for an accident:
1. **Claude does not delete worktrees or temp folders, Feresa does.** `finish_session` takes no paths, so Claude cannot name a wrong one. Feresa removes only what it recorded for this session, and checks each folder again right before: recorded for this session and no other, not used by any other session, not the project's own folder or a parent of one, no link leading outside, no unsaved work, nothing running in it. If any check fails or cannot be answered, the folder stays and is listed. Only unsaved work can be agreed to, in the delete dialog; the rest never.
2. **A guard before shell commands.** A `PreToolUse` hook on Bash and PowerShell refuses a deleting command (`rm`, `Remove-Item`, `rmdir`, `del`, `git worktree remove`, `git clean`, `git branch -D` and the like) that touches the project's own folder from a worktree session, or another session's worktree, branch or temp folder. It also refuses a deleting command aimed at a folder that holds one of those, such as the worktrees folder or the whole temp folder. Subagents are covered too. With no answer from Feresa in 30 s, Claude Code refuses the command: in doubt, nothing is deleted.
3. **Claude is told the rule**: it may only remove what this session made, asks the owner about anything else, and leaves the rest to Feresa.

The guard reads the command's text, so it cannot see a delete hidden inside a script or built up from variables. Protection 1 is why Claude never needs such a command to clean up.

### 6. Safe to remove
- New Feresa tool `finish_session(summary)`. Claude is told: when the work this session was started for is finished, or when the owner asks whether the session can go, check that everything is saved, then call it.
- Feresa checks with the same `survey` the delete dialog uses (#48), so the card shows only when the dialog would have nothing to warn of: files not committed, commits not pushed, a branch not merged. It also looks for commands or agents still running, another chat of the session still working. Anything found goes back to Claude as a list, nothing is removed and no card shows.
- Then Feresa removes the session's extra worktrees and temp files as in 5. Anything it had to leave goes back to Claude as a list too.
- With nothing left, the chat shows the card. Its facts are Feresa's own check, its one-line summary is Claude's.
- The card's button opens the normal delete dialog. It never deletes the session by itself. The session's own worktree goes then, as Claude is still working in it.
- A new turn in the session turns the card grey: "Changed since this check", and the sidebar shows the time again. The card runs no check of its own: opening the dialog does, which also finds a file changed by hand.

### 7. Delete dialog
One check and one button, those of #48; the owner asked that the two not double check them. The recorded worktrees and the temp folder join the same list with their sizes, with no tick of their own. Unsaved work in a recorded worktree is a loss like any other: it is listed, joins the losses `agreed` names, and takes "Delete anyway". Whose a folder is, is checked as in 5, and no button gets past that. This covers sessions whose Claude never called the tool.

### 8. Lower priority for commands
The owner: "yes can put commands behind if I need the PC". While CPU is past its limit, Feresa sets the commands its chats run to below-normal Windows priority and puts them back after. The PC stays usable at once, also for a build already running, with no tokens. Builds only slow down when something else wants the CPU. The CPU number itself stays high until the work ends.

## Subscription rules
Added to `docs/decisions.md` §3: the warning only joins a turn the owner started; it never sends a message as the owner, starts a turn or wakes a chat.

## Checks
- Fake `claude` learns the hook request, so limits, timing, the 30-minute gap, the cap of 3 and the 2 s limit are tested without tokens.
- Every protection of 5 has tests that try to make it delete the wrong thing: another session's worktree, the project's folder, a parent folder, a link leading out, a folder two sessions share, a wrong record in the database.
- That each warning really went out is logged per chat, and tested.
- Ownership tests: two sessions adding worktrees at once, a session's folder shared with another, a worktree with unsaved work.
- One short real run, as the fake cannot show it: that the warning reaches the main Claude and a subagent, and that the guard's refusal stops a command, on throwaway folders.
- Measured checks: idle CPU, and typing speed with the readout showing.

## Left to the builder
Table and message names, the exact wording within the token budget, how sizes are counted without slowing the dialog.
