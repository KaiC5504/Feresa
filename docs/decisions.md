# Feresa: decisions

What the owner has decided and what stands, by topic. Each section keeps the owner's words where they set the intent, and what was built. When a decision changes something, rewrite that section to say what stands now; add a new section at the end only for a new topic. Older versions are in git history, not here. Sample pages are deleted once their pick is built; the pick is recorded here.

## 1. What Feresa is

The owner's own ADE (an IDE for AI agents), built because Orca and T3 Code are feature-rich but do not look the way the owner wants. The owner's requirements:

- The look comes first. Features follow.
- Agents: Claude Code and Codex only. Chatting with them stays the way those tools do it.
- iOS support is a must (§16).
- Any Windows app can be a tab, a game such as Honkai: Star Rail included, without tripping anti-cheat (§15).
- In time, "Claude OS": one system across the owner's laptop, PC, Mac mini and phone (§16).

The goal: a first version the owner uses for real work, then Feresa is developed further from inside Feresa.

**Built fresh**, not forked. Orca, T3 Code and emdash (shallow clones in `D:\Repos\Apps\orca`, `t3code`, `emdash`) are read for ideas; no code is copied.

**Name: Feresa**, the pygmy killer whale, a small cousin of the orca. The owner's rule: offer only names already checked for a clash with another product.

## 2. Standing rules

- **Samples for taste.** "Yes always show samples for pick for taste and visual things, allowed to ask reason/why, can have multiple questions at once."
- **Subagents.** "U may use multiple subagents in OPUS only (latest opus model). Do not use Fable or any below", and "remove never a fork": a fork is fine. Build fast, independent pieces side by side in worktrees.
- **The real Claude Code.** "only use real claude code for agents own self checking if its actually needed. If its not needed, just use FAKE. IMPORTANT." `CLAUDE.md` says how.
- **Pull request or straight to main.** "This should be judged by the Claude itself, if the changes are big that needs extra review, Submit PRs and have agents to review PR. IF its simple like changing some small things, no need File PR." Big or risky (a feature, core or protocol changes, many files): push the branch, open the PR (`Fixes #n`), have fresh agents review the diff, fix, merge. Small (a few lines, a doc, a style tweak): straight to `main`.
- **Build every finished change.** "always build for me as long as it doesnt affect my current work (I will still be the one to click the update button)." Once merged, fast-forward the main checkout and run `tools\update.ps1`; it only stages (§14).
- **No extra apps to install** for a feature (Tailscale was rejected). Everything lives in the Windows app and, later, the iOS app.
- **The crafting-ui house style** (`kaic-taste.md`) is optional: use it where it helps, drop any part that fights a developer tool.

## 3. Subscription use, the official way

The owner: "Claude and gpt will use my subscription usage and not API. And must be legal allowed by Anthropic. Not shady things, just like ORCA and T3."

From Anthropic's [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance) page: Claude Code may run inside another product when the binary is unmodified and each user signs in with their own account through Anthropic's own flow; a product may not offer Claude.ai login or "collect, store, or intermediate" credentials; nothing prevents "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription". OpenAI's [Codex App Server](https://learn.chatgpt.com/docs/app-server) exists to "embed Codex into your product", with ChatGPT sign-in as one of its logins.

Rules Feresa keeps. They are requirements:

1. Feresa runs the `claude` and `codex` the owner installed, exactly as published. It never ships, patches, wraps or replaces them.
2. Signing in happens only in their own flows. Feresa never reads, stores, copies or passes on a login, token or credentials file, and never sets a token variable.
3. API-key variables are removed from every agent's environment and `--bare` is never used (it ignores the subscription login; the docs say it will become the default for `-p` in a future release, and then Feresa must ask for the full mode explicitly). Each chat reads which account the agent reports and warns when it is not the subscription; on the subscription it shows nothing ("On your subscription remove this word too"). The issue writer and the title call stop before asking the model anything unless `init` reports `apiKeySource: none`; a chat whose title call stops keeps its cut first message as its title.
4. The source is public on GitHub under GPL-3.0 (the owner's pick); the history before that stays in the private `Feresa-archive`. Anthropic's pages were read again for it: nothing in them stands against publishing the source or others running Feresa on their own sign-in. Before builds are handed to anyone, read them again, along with the rule against "Claude Code" naming and look-alike visuals.
5. Feresa may say in plain text that a tab runs Claude Code or Codex, but uses neither name nor logo as its own product's.

What Feresa adds to what Claude is sent (not a rule against it, the owner said: "no not hard rule, remove"): Claude Code's to-do tools (`CLAUDE_CODE_ENABLE_TODO_TOOLS=1`; "Keeping it on the TODO List, as long as it doesnt reduce the quality"), Feresa's MCP server with `draft_issue`, `update_draft_issue`, `post_issue` (about 70 tokens for these three) and `propose_issue_batch` (with its line in the server's instructions, about 45 tokens more while Claude Code defers MCP tools' schemas and about 180 if it sends them whole, counted at four characters a token), the title call (§4) and the issue writer's ask (§12). When the owner denies a tool or a plan, the agent is told only that, or the owner's own words.

## 4. How Feresa drives the agents

- **Claude Code**: the Rust core speaks `stream-json` straight to the installed `claude` (`-p`, the documented headless mode). So CLAUDE.md, skills, hooks, MCP, subagents, slash commands and compaction all come from the CLI. The `control_request` / `control_response` messages (permissions, interrupt, mode) are unpublished and can change with a CLI update; the driver sits behind one interface so the official TypeScript SDK in a small helper could replace it. Proofs: `docs/notes/claude-wire.md`.
- **One shared set of items**: each driver turns its agent's stream into whole items (message, command, file change, approval, to-do list, plan, subagent), as T3 Code does. A line Feresa does not recognise is kept out of the chat and logged by kind.
- **Processes**: an idle chat holds no agent process. It stays warm a while after use, is resumed with `--resume`, and is started when the message box gets focus or the first key, so the start hides behind the typing. A turn cut off by a kill or a core restart carries on by itself (`CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1`). A chat is never let go while its background agents run. Chats with Remote Control on stay running past the idle stop, up to the five most recently used.
- **Stop and Send now end only the main session's current command**: the owner, "Send now interupt current running command is meant to be sometimes I wanna stop it halfway but SHOULD NOT INTERUPT AGENTS at all. Only currently running command (by the main session, exclude sub agents commands)". Feresa declares `perTaskStopAffordance` at start (without it Claude Code kills every background agent on an interrupt) and stops one task with `stop_task`. Recorded in `crates/agents/tests/fixtures/stop-task.jsonl`.
- **Claude Code stays on its newest release**: "make sure most important is when opening the app it will be updated with latest models. Because most of the time there is a new model, I will open the app to try out. During mid running sessions its not that common. Just need to make sure 100% that when I open this app it will have latest model serving me already". The core reads the newest version from `downloads.claude.ai/claude-code-releases/latest`, the list Claude Code's own updater reads, when it starts, when a window connects (at most once a minute) and hourly. When the installed Claude Code is older it runs Claude Code's own updater, in the background with its output in `logs\claude-update.log`: `claude update` for Claude Code's own installer, which can swap the program while chats run it, and for a winget install the command Claude Code runs itself (`winget upgrade --id Anthropic.ClaudeCode --exact --silent --disable-interactivity`). Winget gets a release days after Anthropic does (it had 2.1.351 when Opus 5.6 needed 2.1.354), so only Claude Code's own installer serves a new model on the day. While `claude update` runs, a chat starting its Claude waits for it, up to three minutes, and says "Updating Claude Code to 2.1.354 first"; if the update fails it says so and starts on the version it has. A winget update holds nothing. A chat whose Claude runs the old version starts it again on the new one as soon as it has nothing to do (its turn over, no question open, nothing in the background), resuming the conversation and Remote Control. When both installs are there, Feresa runs Claude Code's own. Only one updater runs at a time, also across a core update. A release an update did not reach is tried again after an hour, six for winget. Debug builds never update the installed Claude Code.
- **Remote Control** is Claude Code's `remote_control` control message; Feresa keeps only `session_url` (fixture `remote-control.jsonl`). Whether a message typed on the phone comes out on stdout is not checked yet.
- **Permission mode**: Auto by default (`--permission-mode auto`), §10.
- **A gone conversation**: Claude Code deletes transcripts unused for 30 days; the chat says so and starts a new conversation with the next message, keeping Feresa's copy.
- **Titles**: "it should be shorter in 2 - 3 words (let claude auto give it)". One short `claude -p --model haiku --output-format stream-json --verbose --no-session-persistence --tools "" --setting-sources "" --strict-mcp-config --disable-slash-commands --system-prompt <the title prompt>` after the first message, only on the subscription (§3, rule 3); the cut first message shows until it answers; a renamed chat is never retitled.
- **Claude Code's own side calls are off** for every `claude` Feresa starts, chats, the title call and the issue writer: `CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1` and `CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false`. Feresa uses neither the terminal title nor prompt suggestions. The recording `extra-calls.jsonl` saw neither call from today's Claude Code in a chat turn (stream-json, haiku) with or without the variables, so a turn sends the same tokens as without them; the variables keep a later Claude Code from adding them.
- **Codex** (not built): speak `codex app-server` (JSON-RPC over stdio) straight from Rust, types generated by `codex app-server generate-json-schema`. Orca's `src/main/codex/app-server` is a working example.

## 5. Programs and speed

- **A web-built interface on a light Rust core**, the owner's pick over a hand-built native one: Island exactly as sampled. Tauri 2 for the shell, SolidJS with a virtualised list for the interface.
- **Three programs**: `feresa.exe` (the window; the crate and npm package are still `feresa-desktop`: "I wanna change the exe to be feresa.exe"), `feresa-core.exe` (sessions, database, GitHub through `gh`) and `feresa-helper.exe` (holds every `claude` process and terminal shell, §14). The core is its own program, one per machine, and the window (later the phone) is a client of it, so other machines can be added without a rewrite.
- **Opens maximized**: "Make it always start from full screen", taken as maximized with the taskbar showing. A window taking over from an update keeps the old one's place and size. A no-focus test run is never maximized.
- **The monitor's refresh rate**: "the FPS/Hz in the app should be same as the monitor refresh rate". Painting follows `requestAnimationFrame`, never a fixed timer; the core batches what feeds the screen in 4 ms windows.
- **The window never leaves its own page** and never opens a second window. A link leaves only through a click, as a web or mail link, after a check that refuses anything a browser could misread.
- **Targets**, "take the best of what exists and do better", measured against [ADEMark](https://ademark.dev)'s tests on this PC next to Claude Code alone and Orca, T3 Code and emdash:

| Test | Target |
|---|---|
| Cold start, relaunch | faster than every app measured here; the marks to beat are 1.50 s and 0.57 s |
| New session | under 150 ms |
| First word | no slower than Claude Code alone |
| Typing while 5 agents stream | under 45 ms, never above Claude Code alone |
| Opening a 2,000-message chat | under 60 ms |
| Idle CPU | under 0.2 % |
| Per extra chat | under 3 MB |
| Memory | lighter than every web-built app measured |
| Agent killed, network cut | the task carries on by itself |
| Follow-ups, message box | every follow-up reaches the agent; the box never locks |

- **Rules that follow**: agent output is parsed away from the interface and painted at most once per frame, so streaming never delays typing; long chats build only what is on screen; the window appears first and everything else loads after it; the measured checks (`npm run measure`) run on every change with limits that fail.
- **Fair timing in the measured checks**: the limits stay as set. The files run one at a time, and a second `npm run measure` on the PC waits for the first to end. Opening the 2,000-message chat is timed as a true first open: a fresh page, its fonts loaded as the window loads them before its first render, the chat shown once; the limit holds for the median of seven such pages, and every sample is kept. That median is 54 to 55 ms on a quiet PC, so the room under 60 ms is thin: a busy PC or a little more first-render work takes it over.

## 6. The look

**Island**, picked from two rounds of samples (the Island page is kept as `apps/desktop/tests/measure/island-sample.html`, which the layout check compares against): "Modern UI doesn't mean colourful." Dark only, plain neutral greys, colour only for meaning, blue always means working. A light theme is out unless asked for. The live values are in `apps/desktop/src/styles/tokens.css`.

| Role | Value |
|---|---|
| frame (the sidebar sits on it) | `#131313` |
| page (the content island) | `#191919` |
| surface (cards, selected row) | `#1f1f1f` |
| raised (count pills), composer | `#2a2a2a`, solid `#262626` |
| text / secondary / tertiary | `#eeeeee` / `#b4b4b4` / `#8e8e8e` |
| hairline / stronger line | white at 7 % / 12 % |
| accent, **Frost** | `#c2e4ff`: links, running dots, working marks, the compacting bar |
| running dot on the light selected tab | `#2e7ab8` ("the frost is a little too light" there) |
| done / added / removed / needs you | grey `#8e8e8e` / `#3dd68c` / `#ff9592` / `#ffca16` |
| done on GitHub | violet `#b9a7ff` |
| primary button | `#333333` with a white 12 % hairline and stars (below), `#3b3b3b` on hover |
| selected tab | `#eeeeee` pill, `#151515` text |
| scrim behind a dialog | black at 55 % |

- **Frost** was the owner's pick from the accent samples. Finished marks are grey, not blue: "with the Frost accent, running and finished dots look almost the same." Diff colours and Claude's orange stay.
- **Shape**: the sidebar sits on the frame with no divider; the content is a rounded island (14 px, hairline) inset 8 px. Sidebar rows 38 px, 10 px corners; section headers 11.5 px, weight 650, uppercase, 0.08em, with a count pill; tabs 34 px pills; buttons and chips pills of 34 and 30 px; cards 16 px corners, hairline, soft shadow; the composer 20 px corners, white 10 % edge, deep shadow, with the chat fading out over 24 px above it.
- **The chat column** is up to 1000 px wide (the owner's pick), centred in the room the right panel leaves; the panel gives way before the chat gets narrower than 320 px.
- **Type**: Geist 14 px and Geist Mono 12.5 px ("I prefer Geist for both"), as hinted static copies made by `tools/fit-fonts.py`. Fraunces 600 for page titles. The Latin cuts of Geist and Fraunces load before the first paint (waiting at most 300 ms), so a title does not swap its font when it first shows. No `backdrop-filter` anywhere: one turns ClearType off for the whole window (`src/styles/sharpText.test.ts` keeps it out).
- **Icons**: outline, a fixed 16 px box so they land on device pixels at 150 %. The Claude mark is the real logo from Simple Icons, `#D97757`, 14 px.
- **Scrollbars**: "not nice, the scroll up and down", so a thin pill with no track or arrows, 4 px in a 10 px strip, shown when the pointer is over it; the strip stays reserved so nothing shifts.
- **Hover hints**: Feresa's own small dark box with the grey border, after half a second, showing a button's shortcut (`aria-keyshortcuts`) beside its name in grey.
- **Stars**: "blue is not that good. Keeping darker colour is best ... only have iconic at some places", and "if it can have some stars here and there would make it more smooth and nicer", picked from six rounds of samples. No colour changes: a faint scatter of white stars over the whole window (`styles/stars.ts`), held still because an animation would repaint the window for as long as Feresa is open, with cards, messages, the composer and the terminal solid over it; a constellation behind the top of the sidebar (`shell/SidebarSky.tsx`); two small ones beside the New session title and one above every empty page (`ui/Constellation.tsx`); a shooting star across the sidebar's sky when a session goes from running to idle. "make sure that all buttons become the new version with stars": every primary button, Send and Stop are the dark grey with a hairline, a small constellation and stars along its edges (an empty Send is hollow); other buttons, Queue included, keep their grey with fainter edge stars; text-only controls carry none.
- **Plan marks** (`ui/PlanMark.tsx`, the owner's pick): to do is a grey ring; working is a Frost ring with a small Frost star that twinkles; done is a filled grey circle with a dark star.
- **Motion**: no bounce in a dev tool. Panels ease on `cubic-bezier(0.22, 1, 0.36, 1)` over 420 ms. Animations for new work can come from the Bencho MCP ("Yea can get animations from there"). With Windows' animation effects off, everything snaps or only fades.

## 7. The app icon

"sharp and clear and clean", "just go with this black and white. Depends on user theme", "make sure it's extreme high res", and "it actually looks not too bad with just a line".

- **The mark**: a solid shark fin facing right over one straight tapered line, no tile, one colour. `apps/desktop/src/shell/fin.ts` is the only drawing; `node tools/make-icons.mjs` renders every icon file, `docs/icon/feresa-fin.svg` and the 4096 px PNGs from it.
- **Black or white by the taskbar's mode** (`SystemUsesLightTheme`), switching live, for the tray and the window's icons. The program file's own icon cannot follow the theme, so it is the black fin.
- **Never blurred**: every icon is drawn at exactly the size Windows shows at 100 to 400 %, edges snapped to whole pixels, and the window sets its big taskbar icon itself with `WM_SETICON` at the Windows 11 taskbar's size.
- The sidebar mark is the small fin in the text grey, redrawn for the screen's pixel density.

## 8. The sidebar

- **The top**: the Feresa row with the sidebar's button at its right end, then a strip of two 32 px icon buttons, GitHub and Add project folder (the owner's pick: "Github being there is a little hard to notice and weird"). A new session is the + on a project's row, or `Ctrl+N` for the project in front; there is no big New session button.
- **Size**: "Allow resize the left sidebar (also fully close and open it)": drag its edge, 200 to 480 px, 280 by default, remembered, double-click resets; `Ctrl+B` and its button close and open it.
- **Rows**: "make sure the circle does change colour based on whats the status of that session. Then display the branch name under not the project name. Also display as the folder icon at the front of the folder name." Under the title is the branch (the folder name when there is none), then the session's pull request mark and number coloured by state, `issue-6 ⌥ #7`. After the title come its issues' numbers, `#2 +2`. A folded project's row shows the most pressing hidden status, an unread mark, and a pill when the session in front is inside it.
- **Order and folding**: "Allow reorder by long pressing. drag it up down", "also allow to collapse or expand the sessions in the project". A press held 200 ms lifts a session or a project; `Alt+Up` and `Alt+Down` move the focused row. Order is set by hand only: new sessions and projects go first, and nothing rises on activity. Pinned sessions keep an order of their own. The motion comes from Bencho's Reorder list and Tree view, without their bounce. The core keeps it (`position`, `pinned_position`, `collapsed`).
- **The session in front** changes only when the owner picks one: "Feresa should never switch sessions on its own". When it is archived or deleted, the one the sidebar shows first for its project (its pinned ones first) is picked once and kept, so a session landing at the top later never takes its place.

## 9. Tabs and the right panel

- **Tabs belong to the session**: selecting a session shows its own chats, terminals, diffs and GitHub pages. App tabs will sit pinned at the start of the strip whatever session is selected.
- **Panel buttons**: "putting the left and right panel collapse button here is kinda weird", the owner's pick. Each button sits on its own panel; while the owner has hidden that panel it waits in the tab row (the sidebar's first, before the tabs; the right panel's just left of the window buttons), moving with the panel's motion. Shortcuts `Ctrl+B` and `Ctrl+Shift+B`.
- **Easing**: "The closing panel it doesnt have the smooth animations". Closing, the contents fade and slide 8 px in 160 ms, then the width eases shut over 420 ms with the contents keeping their width; opening, the width eases open and the pieces fade back in from the top down. The chat recentres on every frame. The ease is only for the owner showing or hiding the panel on a session's tabs (its button, `Ctrl+Shift+B`) and for the window crossing 1,180 px. The panel belongs to the chat page: "No animation of the page moving to the right side", so a page without it (the start page, the GitHub page, a session with no tab open) shows at its own full width on the first frame, and coming back shows the chat with the panel already open.
- **The right panel**: resizable from 280 to 560 px, 360 by default, remembered; it hides below a 1,180 px window, on the start page and on the GitHub page. "no need much text or words or buttons. Keeping it clean". Cards, in order:
  - **Issues**: one line per issue (state mark, title on one line, number), the line opens it on the GitHub page. "Issue", or "Issues" with a count.
  - **Plan**: the plan or to-do list with the marks of §6.
  - **Running**: "Running things include commands and agents ... do not display commands run by sub agents". Follows Claude Code's live background list (`background_tasks_changed`), grouped as Agents, Commands, Monitors and Workflows: every agent, but commands, monitors and workflows only from the main session. Each row shows its time; a square stop takes the time's place on hover and stops that task alone. An ended row says done, failed or stopped for 4 s, then fades. Clicking an agent scrolls the chat to it.
  - **Context**: tokens in context over the auto-compact window as `/context` shows it ("100k/400k"), opening to show what uses it, from Claude Code's own report.
  - **Usage**: "Claude · 5-hour limit" and "Claude · Weekly limit", only those Claude Code reports.
  - **Changes**: the count, the base, and one totals line (+ and −) that opens every change in one tab. Once the session has a pull request the card becomes **Pull request**, one line that opens it: "when it has PR already display only PR no need + - changes".

## 10. The message box and the start page

- **T3 Code's layout with Feresa's pickers** (the owner's pick): "It should be just a box that fit just nice a line of sentence. It goes higher when the text needs to go second line/added images/files." Attach, the text, the model chip and Send on one row, growing upward. The focus border is the box's own. The last message ends at least 24 px above it.
- **The line under the box**: on the left the project's folder and the session's branch; on the right the mode, then Worktree on the start page ("switch the position of worktree and auto") or Remote in a chat.
- **The model chip**: shows the model's own name ("just display as Opus 5.5 no the claude-opus-5-5"), with no down chevron ("User will know click to change"). Its list holds the models; on the start page an Agent group (Claude, and Codex shown but not pickable until built) sits above them ("Just having the models and allow it switching claude/codex inside"). The model under the pointer opens its efforts beside it at once ("Have a > icon at the side of the model"; the `>` is a plain glyph with no box of its own); picking an effort sets both. The menu keeps one width.
- **The newest model of a family**: "always use the latest opus model if the user last selection was opus ... Make sure auto for already active chats too", and "no need to keep watching, just on restart check for latest model, if it has replace all chats model with the latest of the same type model eg opus 5.5 to opus 5.6". Each time a chat's Claude starts, a chat on a family's model by its full name (`claude-opus-5-5`; families Opus, Sonnet, Fable, Haiku) starts on the family's alias (`opus`) when Claude Code offers it, which Claude Code resolves to the family's newest and so follows later releases by itself. It is decided before `claude` starts, so nothing is sent to switch models and it costs nothing. The last pick goes along, and the start page shows the same, so new chats start there too. Default is left to Claude Code; an older model picked on purpose lasts until the chat's Claude next starts. A newer model shows once the installed Claude Code knows it, and Feresa keeps Claude Code on its newest release (§4).
- **Modes**: "it should be auto mode like current so its good to keep running. Please do make that the default and allow me to switch": Auto, Ask before acting, Accept edits, Plan. A new chat starts on the last picks of model, effort and mode ("Model selection please select the same as previous selected"), but never in Plan; approving a plan returns to the mode before it.
- **Remote Control**: "Make it like a small Remote Logo I click then its remote on/off accordingly (default to on)". Per chat, on by default; "Dont want this remote control is on showing in the chat", so the button alone shows its state and link.
- **Pictures and files**: "The images pasted that is still in textbox will gone if I switch to another session ... allow drag file/images/ or anything to the textbox from file explorer". PNG, JPEG, GIF and WebP attach as pictures (about 96 px tall, name small under); any other file or folder becomes a chip with its mark, name and kind ("display the PDF as PDF file at the top like how pasted images looks like"), sent as `@` references after the text and shown as chips on the sent message. Both stay with the draft through switches and restarts. A drop works anywhere on a chat or the start page; the attach button takes any file; typing `@` still writes a path. A file dropped on a terminal pastes its quoted path.
- **Commands**: typing `/` lists Claude Code's commands. The start page has no Claude running, so the core keeps the list Claude last gave in any of the project's chats, open in the window or not; a project where it has given none yet gets the last list from anywhere, without the commands that belong to a project. Until any are known the list says "Commands appear once Claude starts."
- **Queue**: a follow-up sent while Claude works is Queued, with **Send now** ("So important ones can allow me to send now"). Esc in the box stops the agent.
- **The start page**: "Start Page is better". A project's + opens it at once; the session, its worktree and its first chat are made on Send, and Send opens the chat on the same frame with the message already showing; leaving the page makes nothing. The page stays until the owner leaves it (a session, the GitHub page, Esc, a notification's chat, adding a project) or its project is removed: nothing else in the background closes it, not a session finishing, being archived or deleted, a new one landing at the top, or another start failing (that one says so in a notice and keeps its message for its own start page, or joins it to what is typed when that page is in front). If the session behind it goes, another is picked quietly behind the page (§8). If the core cannot make it, the message goes back to the start page with why.

## 11. The chat

- **No title header** ("there is no need title for this. because title its already at the side panel session, and also the top tabs") and no context line under the box (the Context card has it).
- **Messages**: the owner's is a right-aligned bubble with its pictures at the bubble's left; a click opens a picture large, flying out of its thumbnail (Bencho's image view, 300 ms), with arrows through several. The reply is plain text with cards; a single line break shows as one. Links open in the system's browser or mail app, except links to the project's own GitHub issues and pull requests, which open on Feresa's GitHub page.
- **Steps**: "This one line can be live too ... change from Ran 4 commands to 5, read 2 files." A run of steps between two pieces of text is one line counting what is done, opening to the list. Paths start at the project folder ("Can only display the file path from the project repo"). An opened run or agent stops at 360 px and scrolls inside itself ("instead of keep scrolling up its only being scrolled in its on window"), in its box with the normal icons.
- **The waiting line**: "some kind of indicator at the chat there to know that claude has received", picked "claude code stars" in Frost. Claude Code's spinner star, "Thinking…" and the seconds, `(12s)` then `(1m 3s)`, at the end of the chat whenever a turn is under way and nothing has moved for 1 s (at once after Send).
- **Compacting**: "just show Compacting, then the green bar at the side goes more not reduce. Then the seconds displayed there show as 10s then if it goes to minute show 1min 3s." A card with the token count falling toward an estimate, "Compacting" and the time, and a Frost bar that fills; then "Compacted 522k → 35k tokens · 14s" in place.
- **Questions**: a typed answer wraps up to eight lines ("just make it go second line"); Enter sends once every question is answered. "after I type and answer, it shows answered not the one I sent", so an answered card keeps the picked options lit and the typed answer showing.
- **Permissions**: Allow once, Allow for this session, Deny; the sidebar row reads "Needs you". A sub-agent's permission shows in the main chat.
- **Working**: a chat whose background agents still run counts as working ("it shows grey dot but its actually is still running by parallel agents"): its dot stays Frost and Quit and Update count it. Background commands and monitors do not, since a dev server or a watcher can run for good.
- **Notifications**: a Windows notification when an agent finishes or needs the owner.
- **Switching**: "the text in the chats will kinda flicker". The chat in view stays until the next is ready (at most 250 ms), then they swap on one frame, the next already at its end. No fade.
- **Failures**: a chat that failed shows Retry under its last notice.

## 12. GitHub

The owner asked for GitHub as "the part of Orca they miss and need now": issues and pull requests shown as GitHub shows them, created from the app, a worktree per issue or pull request, removed with its session. The design came from four rounds of samples.

- **Through `gh` only**: Feresa stores no token (`FERESA_GH_EXE` overrides the program); calls time out after 30 s. Without `gh` the page says how to install it.
- **The page**: the GitHub button under the brand fills the island with one project at a time, switched with the project button and remembered. Issues and pull requests read like github.com: rendered bodies, timeline, reviews with their lines, commits, checks, changed files (files on the left, the picked diff on the right). Comment, close, reopen, New issue, New pull request from a session's branch.
- **Start session** from an issue or pull request opens the start page with a worktree on `issue-<n>` or the pull request's head. **Several at once**: a tick box shows on hover in the issue list, and a bar offers One session (one worktree, `issues-<a>-<b>-…`, past five issues `issues-2-3-4-5-6-and-3-more`) or N sessions (one `issue-<n>` worktree each), starting at once on the last picks. An issue already in a session cannot be ticked, so no issue ends up in two sessions. A session holds several issues; its pull request says `Fixes #n` for each.
- **Draft issues in the chat**, the owner's own idea: "I list multiple issues to claude then it can create draft issues for me then propose something like an issue card in this current chat ... I can either Post it myself or ask claude to post it for me." One card per draft, editable, discardable, postable, through Feresa's MCP tools (§3). Posting goes through the chat's permission mode.
- **Issues to work on together**, the owner's own idea: "when I ask things similar like this ... claude can prompt me a card that contains list of issues that can be worked together in one session and worktree. Just the same as how I do that myself selecting multiple and work together in the github page in this app." Claude calls `propose_issue_batch` (the issue numbers and one line on why) once per batch; it asks no permission and the core keeps nothing, as the card is the chat's own item. One card per batch: each issue with its state, title and number, and a click on the row opens it. The card asks GitHub each time it shows, and an issue is ticked only once GitHub has answered that it is an open issue; one closed, not found or already in a session (archived too, as on the GitHub page) cannot be ticked, its "In a session" opens that session, and a lookup that failed offers Retry. Sessions started from the card store issue links as the page's do. One session and N sessions (Start session for one) start them exactly as the GitHub page's bar does, on the same picks, and the chat stays in front. The card and the page share one start per project at a time, so no issue lands in two sessions. With nothing ticked and every issue in the one session, the card offers Open session.
- **Claude writes an issue on the New issue page**: "A, fill the form. Do make sure use the real claude logo, and secondly use usage from subscriptions, make sure follow anthropic rules." A box above the form and a Write button with the Claude logo; Claude's answer fills Title, Description and Labels (only the project's own), and nothing is posted until Create issue. Write becomes Stop while it runs. The run: `claude -p [--model --effort] --output-format stream-json --verbose --json-schema <title, body, labels> --no-session-persistence --tools Read,Grep,Glob --setting-sources "" --settings {"disableAllHooks":true} --permission-mode default --permission-prompts none --strict-mcp-config --disable-slash-commands --append-system-prompt <the ask>` in the project's folder, ended unless `init` reports `apiKeySource: none`, five minutes at most, one run per project.
- **A session's pull request**: "by matching the session's branch, not only one made with Feresa's own Create pull request button". The core asks GitHub for pull requests whose head is the folder's branch (`queries/branch_pulls.graphql`) after each turn and when sessions are listed (once a minute per folder, one lookup per folder at a time): this repository's newest open one wins, else the newest of any state; the default branch gets none. A link carries its `head` branch when the core found it by branch or Create pull request made it, and follows that branch: on another branch it becomes that branch's pull request or goes. A link with no head (the pull request a session started from, one from a fork, links from before heads) keeps its pull request in a worktree; in the project's own folder it takes the head of the branch that answers with it and goes on the default branch. git failing, or a rebase under way, changes nothing.
- **No refetch on switching**: "there is no need for every time switching sessions/tabs need to refetch this". The window keeps each issue's and pull request's last summary (`localStorage`, 200 at most) and asks again only when there is none, a turn ends, the core's stored state or title disagrees, or it is over 10 minutes old.
- **Speed**: "it takes some time to load the issues and PRs? can speed up?" The core keeps the last answer for each list's first page, each item and each pull request's files (`<data>\cache\github\`); a page shows the kept copy at once and the fresh one replaces it quietly. A list's top 5 items are fetched ahead, a hovered row first. A pull request is asked in two halves side by side and its file pages together.
- **Images**: "portrait image also takes a very long of the page ... speed it up faster". At most 420 px tall, sized before they load, a click opens the full file in the picture viewer. The core fetches them only from `github.com` and `*.githubusercontent.com`, sends a copy at most 1600 px, and keeps them on disk (`cache\github-images`, 200 MB). People's pictures show beside their names ("is it possible to fetch the profile pic?").
- **Colours**: closed-as-completed issues and merged pull requests are the violet `#b9a7ff`; open is green, closed grey.

## 13. Keeping the data safe

The owner's whole data folder once vanished while Feresa ran, cause unknown: "make sure future will not happen again."

- **Backups beside the data folder**, in `%LOCALAPPDATA%\Feresa Backups` (`Feresa Dev Backups` for the dev app; `FERESA_BACKUP_DIR` overrides): a copy of `feresa.db` when the core starts, every 30 minutes while something changed, and when it stops cleanly. The newest 20 are kept, plus the newest of each of the last 14 days.
- **A missing database comes back by itself** from the newest backup that passes SQLite's check, and the window says so.
- **An update never runs on missing data**: the new core makes a fresh backup first, and the update stops if it cannot or the database is gone.
- The database moves forward only: once a build opens it, older builds refuse it.

## 14. Updates, the helper and installing

- **Updates without stopping the work**: "can u allow update the current Feresa app into latset version without stopping the working agents/sessions", and "can my app be hot reload". `tools\update.ps1` stages a build in the data folder's `update`. An update of the window alone goes in by itself at a quiet moment (5 s without input while in front, 1 s when behind), with no gap on screen, bringing back the session, tab, drafts, widths and panels; it waits while a menu, dialog, picker or unsent answer is open. Afterwards "Updated, nothing was stopped" shows briefly.
- **The agent helper**: `feresa-helper.exe` holds every `claude` process and terminal shell, one per data folder, so a core update or crash interrupts nothing: answers keep streaming, questions stay open, Remote Control stays connected, terminals keep their shells. Such an update needs no click either. The owner's answers on its design: an update that changes the helper while something runs offers "Update and restart" or "Update when nothing is running"; the helper restarts a crashed core (after 1 s, 3 times at most) even with the window closed; with no core, agents run on alone for 30 minutes; a full-screen terminal program is made to redraw; an agent's raw output is kept on disk (`tapes`) while it runs. Wire format: `docs/notes/helper-protocol.md`.
- **Only a restart waits for Update**, which lists what runs first. Quit ends everything, the helper too; closing the window changes nothing.
- **Installed in `D:\Apps\Dev\Feresa`**: "I cant find this app in pressing windows key and search the name". `tools\install.ps1` copies the three programs there and adds a "Feresa" Start menu shortcut; the in-app update swaps new programs into that folder. Claude stages every merged change and never presses Update, quits Feresa or stops its programs (§2).

## 15. App tabs (planned, #7)

The owner: no alt-tabbing between a game and the agents, and "Not only games": any Windows app, Discord too, can be a tab. "Use the least-risk way": to the game it must look like the owner simply playing it.

- **Form**: the app keeps its own real window, docked in the tab area, with one key that hides the sidebar; keyboard and mouse go straight to it. One tab in front at a time. An app becomes a tab by picking an open window, or from a saved entry that starts it the normal way and then docks it; Feresa never starts a game as its own child. A docked app keeps running (sound too) and stays in the taskbar and Alt+Tab. A global hotkey switches away from an app that grabbed the mouse.
- **Docking, not embedding or streaming**: making the app's window a child of Feresa's alters it from outside and breaks focus and fullscreen; streaming its picture adds delay and synthetic input. Both are ruled out on the PC.
- **Two docking modes**, per app. *Fit to the tab* for ordinary apps: Feresa moves and sizes the window over the tab area and hides it on a switch. *Hands-off* for games with anti-cheat (the game runs as administrator, and Windows does not let a normal program move or resize an administrator's window anyway): Feresa never moves, sizes, hides or restyles the game's window; the game runs windowed at a size from its own settings, and Feresa opens a hole in its own window over it (a window region, `SetWindowRgn`) that closes on a switch. The only thing done to the game is bringing it to the front, as Alt+Tab does.
- **Rules for games**: no launch arguments (a launcher's launch-argument feature led to a ban); Feresa and the agents never run as administrator; nothing topmost or transparent over a game. Honkai: Star Rail's anti-cheat is a kernel driver with no published list, so nothing is guaranteed safe; window tools such as FancyZones have no known bans.
- **Notifications**: when an agent finishes while an app tab is in front, Windows' own notification plus a badge on the agent's tab; clicking either jumps to it.
- **First, a throwaway spike** on an administrator window such as Task Manager, then the game: reading its position and bringing it to the front from a normal program; the hole showing the right window with clicks landing on it; the game's title bar in the hole; Windows notifications while the game is in front.

## 16. The iPhone app and other machines (planned, #8 to #10)

- **The phone is a remote for the agents on the PC**, nothing else: list sessions and their status, read and reply, approve or deny permissions, start a session, and get a push when an agent finishes or needs the owner. No app tabs or games on it. It works from anywhere; the PC must be on.
- **References**: T3 Code's phone registration (`apps/mobile/src/features/agent-awareness/remoteRegistration.ts`) and Orca's push (`src/main/runtime/push`) and remote simulator (`src/main/emulator`).
- **The link**: built into both apps, no extra app. Peer to peer, encrypted end to end, found through a public rendezvous service, falling back to a relay that cannot read it; same-network pairing by QR. The owner's VPS is the last-resort relay only: the owner "prefers the phone link not to go through it". iroh is the front-runner (devices dial by public key, official Swift package, self-hostable relay). Push goes straight from the PC with the owner's Apple developer key.
- **The app**: SwiftUI calling the shared Rust code, not Tauri's iOS target; San Francisco as its font.
- **Other machines**: a core on each machine, clients reaching them over the same link. A Mac core waits for the new Mac mini.
- **Mac tabs**: the Mac is reached over SSH and shows nothing on its own screen. Step 1, the headless iOS Simulator's picture in a tab (Orca streams it with `serve-sim`, unverified for a `simctl`-only boot and needing the owner's OK to install on the Mac; polling `simctl io screenshot` is the sure fallback). Step 2, the Mac's screen, by docking the owner's moonlight-qt window as an app tab; it waits for the Mac mini, since the borrowed laptop allows no remote-screen tools.
- **SSH host tabs** (idea): a tab on a host such as the VPS shows its folders beside the command line, as emdash does with SFTP.

## 17. Still open

Open work is tracked as GitHub issues, not here. Planned features: Codex in the chat (#5), appearance settings (#6), app tabs (#7), the iPhone app and link (#8), Mac tabs (#9), SSH host tabs (#10), benchmarks against the other apps on this PC (#11). Still to be sampled: the look of the settings screen, the game tab's chrome and the iPhone app.
