# Feresa in brief

What stands today. `docs/decisions.md` holds the owner's decisions by topic, with their words; `grep -n '^## ' docs/decisions.md` lists the sections, and only the ones for the topic at hand need reading. `docs/progress.md` is how to build, run, update and check.

## What it is

The owner's own ADE: a Windows app for working with Claude Code through the owner's installed CLI, built from scratch because Orca and T3 Code do not look the way the owner wants. The look comes first, then features. Later it grows into one system across the owner's PC, laptop, Mac and iPhone (§16); moving a session between the PC and the laptop (§20) and working with the other one's sessions from here (§24) are its first parts.

Built so far, all merged into `main`: Claude chat, rewinding and forking one, sessions, worktrees, terminals, changes, the right panel, in-app updates, GitHub issues and pull requests, issues kept on this PC for a project without a GitHub remote, draft issues and cards of issues to work on together in the chat, Claude working through the issues by itself up to the merge, those the owner ticked or those it picked and split over sessions (§12), pull requests a chat hands over, which Feresa merges once their checks have passed, and then runs the project's own command and installs its iPhone app (§12), the agent helper (a core update stops nothing), Claude Code kept on its newest release, browser tabs without ads that Claude can work in too, with a small live preview and Feresa's own developer tools beside the page and the cookies from Chrome at one press there (§19), a tab with an iOS simulator that runs unseen on the Mac, which Claude can use too and which opens by itself when it does (§16), a tab that is Godot's own window, the game or the editor, which Claude can use too and which opens by itself when it does (§15), a tab on an SSH host with its folders beside the command line (§16), a tab with another device's screen, whose own screen is off meanwhile (§27), the first stage of the iPhone app (what waits, works and finished, answers to it, chats to read and write in, new sessions, messages that wait while the PC is away, and notifications, §16, and files both ways, §26, with every paired device), moving a session to another paired device (§20), a check on the Devices page of whether each device and the Mac is ready for work (§20), running heavy builds and tests on one, whole test runs on the laptop first and the rest by itself once this PC is full (§21), and sending each new version to the laptop, which puts it in by itself once idle (§14). A chat can start without a project, for a quick question or to talk a new project through, and becomes one with its plan and files on the owner's click (§29). The start page lists what Claude's commands keep failing on, on every device, with the install or a session that fixes the cause one press away, or by itself (§30). Every program a session starts is listed and stopped with proof, by the owner and by Claude (§23). The session's files are a tree in the right panel and open in tabs to edit, Markdown as it reads, scripts and programs run from there, and Claude opens one where the owner has to do something (§25). The right panel shows the PC's CPU, RAM and disk, all sessions together leave the owner some CPU while somebody is at the PC and the Claudes overloading it are told to ease off (§5), the build files of long sessions are kept small (§5), and a session's Claude says when the session is safe to remove (§11, §13).

## Standing rules from the owner

The owner's own words for each are in §2.

- **The owner picks by feel.** For every taste or visual choice, show live samples (a page in `docs/ui/<topic>-round-N.html`, deleted once the pick is built) and take the pick. Asking why is fine, and several questions can go at once.
- **Record decisions in `docs/decisions.md`**, by topic: the owner's words and what was built. A change rewrites its topic's section to what stands now; a new topic is a new section at the end. Update this brief when a standing rule or the look changes.
- **Subagents run on the latest Opus only** (`model: "opus"`), never Fable or below; forks are fine. Build fast; run independent pieces side by side in worktrees.
- **Subscription use, the official way** (§3). Feresa runs the owner's own unmodified `claude` on their own sign-in; never API billing, never read, copy or pass on a login or token. Never `--bare`.
- **The real Claude Code only when a check truly needs it.** Everything else, tests and the dev app included, runs the fake `claude`; see `CLAUDE.md`, "Testing without spending tokens".
- **Pull request or straight to `main`: Claude judges.** Big or risky changes are reviewed by a fresh agent, then pushed once as a PR and handed to Feresa, which merges it (§12); small, simple ones go straight to `main`.
- **Build every finished change for the owner** (§14): after each merge into `main`, Feresa runs the project's command (§12), which fast-forwards the main checkout and runs `tools\update.ps1 -AfterCI`; that waits for CI to pass. It only stages the build for the running Feresa in `D:\Apps\Dev\Feresa`; it must not affect the owner's current work, and Claude never clicks Update.
- **The owner names the device, and a moving session never leaves the owner's network** (§20): Claude always asks which device a session moves to, and the owner's computers talk only over the owner's own network.
- **Our own, not somebody else's** (§2): "We make ours and only ours". No ready-made tool or program does a feature's work.
- **Checks stay out of the way** (§2): no sound, nothing on the owner's screen, never taking the front.
- **Normal use first** (§2): rare cases hold nothing up; they are named in the report, and filed only when they could do real harm.
- **Fix it, don't file it** (§12): what a session finds in the part it changes, in normal use and small, it fixes in the same work. Feresa refuses an issue of Claude's own without a reason why it was left.
- **No extra apps to install** for a feature (Tailscale was rejected). Everything lives in the Windows app and the iPhone app.
- **A session's Claude removes only what its session made** (§3, §13): "do not want accident". Feresa does the removing, never on a guess; any other folder goes only on the owner's click.
- **No agent reads what a stranger wrote on GitHub until the owner allows it** (§28), and a session that has read some has its risky commands wait for the owner. A stranger's code, from a pull request or a branch, runs only once the owner allows it.
- **Only the owner approves a skill** (§22), on its card, with their PIN or, if they chose so, just the button. Nothing in a skill is ever run before that, and no tool of Claude's can approve one.
- **Names and anything that could clash** with another product: offer only ones already checked.
- The crafting-ui house style (`kaic-taste.md`) is optional here: drop any part that fights what a developer tool needs.

## How it is built

- Three programs side by side: `feresa.exe` (Electron window, SolidJS; the installed file is a small launcher, `crates/launcher`, and the window itself is in the data folder), `feresa-core.exe` (Rust; sessions, database, GitHub through `gh`), `feresa-helper.exe` (holds every `claude` process and terminal shell). The database only moves forward (§13). Web pages are `<webview>` parts of the interface, each in a process of its own, on Electron's own Chromium; none runs before the first page (§19).
- Paired devices talk core to core over iroh (`crates/link`), with no relay and no lookup service. Nothing is open on the network before the first Pair a device (§20). A command for another device is `feresa-core on <device> -- <command>`; while it runs, a strip on top of every message box shows it with that device's load (§21). For the sessions of another device the window opens a second connection to its own core at `/device/<id>`, which passes it on over the link; `apps/desktop/src/devices/hub.ts` makes one list of them and sends each request to the core that has the session (§24). Files git does not carry go to another device from the Devices page, and any file to and from a paired iPhone (§26).
- The core speaks `stream-json` straight to the installed `claude` (§4).
- The iPhone app (`ios/`, SwiftUI) reaches the core of each of the owner's devices over a peer-to-peer link (iroh) of its own that its Rust library `crates/phone` holds; paired with one, it is paired with all of them; the two speak `crates/phone-protocol`, which only grows. No link is open until a phone is paired (§16).
- Performance targets, "beat the best": new session < 150 ms, typing while streaming < 45 ms, 2,000-item chat < 60 ms, and the measured checks enforce them (§5).

## The look

Island (§6), dark only, plain greys, colour only for meaning, blue always means working.

- Accent **Frost** `#c2e4ff`; on the light selected tab the running mark is `#2e7ab8`. Finished plan and panel marks are grey `#8e8e8e`; GitHub "done" is violet `#b9a7ff`.
- **Geist** 14 px and **Geist Mono** 12.5 px, as hinted static copies made by `tools/fit-fonts.py`; Fraunces for page titles. The owner changes the fonts, the sizes of chat, code and terminal, and the window's zoom in Settings (§6), so a size in a chat is written from `--fs`, one of code from `--fs-code`. No `backdrop-filter` anywhere: it turns ClearType off. The composer is solid `#262626`.
- Chat column up to 1000 px, centred in the room the resizable right panel leaves. The composer is T3 Code's one-line layout with Feresa's pickers; the agent is picked inside the model chip (§10).
- Commands and code in a reply are Terminal blocks: darker than the chat, the language's name on top, a white Copy button (§11). Replies themselves are short and skimmable, by the rule every chat gets (§3).
- Right panel cards, in order: Progress, Running; the Files button swaps them for the session's file tree (§25). Context and usage are small bars in the line under the message box (§10). The session's issues and its pull request, or its changes until there is one, are small marks at the end of the tab row, and the pull request's mark shows how its checks go (§9). A session's pull request also shows as a mark after its branch in the sidebar (§8). CPU, RAM and disk stay at the very bottom, under the cards; the Claudes that overload the PC are told by themselves (§5).
- A web page is a tab in the session's strip: one address row, the page under it, no right panel. History, Bookmarks and Downloads are a small pop-up at its menu button; questions, downloads and Find are cards in its top right corner. A new page shows "your work first" (§19).
- Attach, Add project folder and the browser's Open file open Feresa's own picker, Places; no click in it may redraw it (§18).
- Motion: no bounce in a dev tool; panels ease on `cubic-bezier(0.22, 1, 0.36, 1)` over 420 ms; animations for new work can come from the Bencho MCP.
- Compacting: the chat's lines fall into a black hole, which becomes the small mark before "Compacted 522k → 35k" (§11).
- Icons: outline, fixed 16 px so they land on device pixels at 150 %.
- Stars: a faint, still white scatter over the whole window, a constellation at the top of the sidebar, beside the New session title, above every empty page and on each device that is on in the Devices page, and a shooting star when a session finishes. Primary buttons, Send, Stop and Update are dark grey `#333333` with a hairline, a small constellation and edge stars; other buttons keep their grey with fainter stars. Nothing is tinted.
- Status marks on session rows, folded projects and chat tabs, one each: twinkling Frost stars running, the same hollow and still waiting for something, a yellow moon needs you, a white ringed planet finished and not seen, a red falling star failed, a grey point idle (§6). A session that moved away or is arriving shows the other device's icon there instead (§8).
- Logo and app icon: a crescent moon ringed by a comet, no tile, black on a light taskbar and white on a dark one (§7).

## Still open

Open work is in GitHub issues (`gh issue list`). The desktop window is Electron (#86, `docs/decisions.md` §5). Start no work that only fits Windows. The owner's hand checks are in `docs/progress.md`, "What is next".
