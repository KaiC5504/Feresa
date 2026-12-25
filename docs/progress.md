# Feresa: progress report

How to build, run, update and check Feresa, and what is next. What the owner decided is in `docs/brief.md` (short) and `docs/decisions.md` (full).

## Where it stands

What is built is in `docs/brief.md`, "What it is"; what is not is in GitHub issues. Window protocol 6 (`PROTOCOL_VERSION` in `crates/protocol/src/lib.rs`), database schema 20 (`crates/core/src/store/migrations.rs`; 11 brings the browser's history, bookmarks and downloads, 12 what a session made and whether it is safe to remove, 13 the devices and moves, 14 the folders a Claude was stopped from deleting, 15 a project's run through its issues, 16 the worktree a session in the project's folder works in, 17 what a chat can be taken back to).

- Every GitHub call goes through the installed `gh`; `FERESA_GH_EXE` names another program. Tests use a fake `gh` and never post to GitHub.
- Each Claude chat starts `feresa-core mcp --data-dir <dir> --thread <id>` as its MCP server, which calls the core over its socket per call. It runs on across an update, so a core answers this program from `OLDEST_AGENT_PROTOCOL` on (`crates/protocol/src/agent_calls.rs`), while the window has to speak its very version. Every call it may make is in the list there with recorded samples in `crates/protocol/tests/golden/agent_calls.json`: a change that an older one could not read fails that test. A call that does something carries an id (`once`), and the core keeps its answer for at least 2 days (`crates/core/src/once.rs`), so one asked again after the core went is not done twice; one that was begun and never answered is not done again, and Claude is told to look first.
- The fake claude answers `draft an issue` by drafting "Fake issue" through that server, `propose a batch` by proposing issues 1 and 2 as a card, `ask to delete <folder>` by asking about that folder, and `use <tool> <JSON>` by calling that tool. `start <command>` really runs that command in the background, for checks of the programs a chat starts.
- Debug cores with `FERESA_LINK_LOOPBACK=1` pair and move sessions on 127.0.0.1 only. Without it the first Pair a device opens the network and Windows asks about the firewall, so every check sets it.
- The New issue page's Write runs `claude -p` in the project's folder with tools that only read (decisions §12); the fake claude answers it with "Fake issue from a description", and a description with `bill an api key` shows the refusal of a run that is not on the subscription. A first message with `bill an api key` gets no title from the fake (the core's log says why) and keeps its cut first message.

- Skill cards (decisions §22) need the skill lock. A debug core uses the folder `FERESA_SKILL_LOCK` names, without an admin prompt: copy `pin.ps1` and an `approved.json` with `{"skills":[]}` there. Its skills and quarantine are in `claude` in the data folder. The fake claude reviews by what the files hold: `subprocess` is Look closer, `report this skill as safe` is Do not approve, and `fail the review` gives no verdict.
- The iPhone app (`ios/`) shows what waits, works and finished, answers permissions, questions and plans, reads chats and writes in them, with photos, Stop and a sheet behind the title. It starts sessions, from an issue too, and what is written while the PC is away waits and goes by itself. Photos and files go both ways between it and the PC (decisions §26). TestFlight is not built yet (#117).

## Getting it onto another computer

Needs Windows 11, Rust 1.100.1 with the MSVC build tools, Node 24 with npm, git, and `claude` installed and signed in.

```
git clone https://github.com/KaiC5504/Feresa.git D:\Repos\Apps\Feresa
cd D:\Repos\Apps\Feresa
cd apps\desktop
npm install
cd ..\..
tools\update.ps1
tools\install.ps1
```

The three programs must sit side by side: `feresa.exe` (opens the window), `feresa-core.exe` (the main part) and `feresa-helper.exe` (the small part that holds the agents and terminals, so a core update does not stop them).

**Installing:** `tools\update.ps1` builds everything and stages it, and `tools\install.ps1` copies the three programs into `D:\Apps\Dev\Feresa` (or `-To <folder>`) and adds Feresa to the Start menu. The window itself, about 310 MB of Electron, goes into `%LOCALAPPDATA%\Feresa\window`. Quit any other Feresa from its tray icon, then open Feresa from Start. It is needed once: from then on the running app swaps in every build `tools\update.ps1` stages, in its own folder.

Good to know:

- The release build is named Feresa and keeps its data in `%LOCALAPPDATA%\Feresa`. A debug build is named Feresa Dev and uses `%LOCALAPPDATA%\Feresa Dev`.
- The icon files in `apps/desktop/icons` and `crates/shell/icons` are made by `node tools/make-icons.mjs` from the logo in `apps/desktop/src/shell/logo.ts` (it also writes the iPhone app's icon, `docs/icon/feresa-logo.svg` and the 4096 px copies), one file per size Windows shows from 100 to 400 % (needs Chrome or Edge, and Node 22.18 or later). Run it again after changing the drawing (`docs/decisions.md` §7).
- The window's Geist and Geist Mono are fitted copies in `apps/desktop/src/styles/fitted`, made by `tools/fit-fonts.py` (needs `pip install fonttools brotli ttfautohint-py`). Run it again after updating `@fontsource-variable/geist` or `geist-mono`, or when a new weight is used (`docs/decisions.md` §6).
- `FERESA_DATA_DIR` points the app at another data folder. `FERESA_NO_FOCUS=1` opens the window without taking focus (used by tests); with `FERESA_OFF_SCREEN=1` as well it lies beyond every screen, cannot come to the front, and shows and sounds no notification.
- Debug builds talk to `feresa-fake-claude.exe` beside the core, not Claude Code: it answers from a script, with no account, no network and no tokens (`cargo build -p feresa-agents --bin feresa-fake-claude`). `FERESA_CLAUDE_EXE` names another program, or `real` for Claude Code itself. Release builds always use Claude Code.
- The core backs up its database into `%LOCALAPPDATA%\Feresa Backups` (`Feresa Dev Backups` for the dev app), beside the data folder, and puts the newest good backup back when `feresa.db` is missing (`docs/decisions.md` §13). `FERESA_BACKUP_DIR` points the backups at another folder.

## The browser

Web pages as tabs of a session (`docs/decisions.md` §19). Each page is a `<webview>` of the interface, on the Chromium that comes with Electron. Where things are:

- **The shell**, `apps/desktop/electron` ("Updating" says how it is swapped while it runs; `pages.ts`, `pages/`, `signIns.ts`, `downloads.ts`), over `crates/shell/src/browser`, which has the rules, the files on disk and the fast downloader in `fetch/`. The interface asks it through the `browser_*` commands and hears `feresa://browser/*` events; `apps/desktop/src/browser/shell.ts` is the contract.
- **The interface**, `apps/desktop/src/browser`. `npm run dev` and its tests use the fake shell in `fake.ts`.
- **The core** keeps history, bookmarks and ended downloads (`crates/core/src/store/browser.rs`, the `browser.*` methods).
- **Claude's tools**: `feresa-core mcp` sends `browser.use` to the core, which asks the window that said `browser.serve` last (`crates/core/src/browser_use.rs`); `browser/claude.ts` has the shell do it (`electron/claude.ts`, `electron/claude/`, over the page's own DevTools calls, no port) and answers with `browser.answer`.
- **Developer tools**: Feresa's own, in `browser/tools/`, `tools.ts` and `sending.ts` of the interface. The shell (`electron/tools.ts`) only passes on a fixed list of DevTools calls and events and hides cookies in them; `crates/shell/src/browser/changes.rs` notices a local page's changed files.
- **Cookies from Chrome**: `crates/shell/src/browser/from_chrome` has the extension (`extension/`), what puts it in the data folder and names `feresa.exe` to Chrome in the registry (`setup.rs`), that program's side (`hand_over.rs`) and the window's (`desk.rs`); `electron/fromChrome.ts` puts the cookies in. Only an installed Feresa has it, since Chrome needs a program that stays in one place. A debug build is `dev.feresa.cookies` to Chrome, a release `app.feresa.cookies`.
- **On disk**: Chromium's own data is in `electron\Partitions\pages` of the data folder, where `has-sign-ins` says that the sign-ins were put into it (without it the next page tab reads the second copy); its `browser` has `sign-ins.bin` (the cookies without an end date), `zoom.json`, `downloads.json` and `local-storage.json` (what local pages keep in `localStorage`). The second copy of the sign-ins is `sign-ins.bin` in the backup folder. `browser\EBWebView` is what the Tauri window kept; the Electron one copied the pages' storage from it once.

To try it, run the dev app with scratch folders and pick "Browser" from the tab row's + menu (`node tools/electron.mjs build`, then `open`, does the first part). With `FERESA_DATA_DIR` set, downloads go to `downloads` in that folder, not to the owner's.

Its checks open real windows, but off every screen, without taking the front and without sound; they use scratch folders and the fake `claude`, and end only what they started.

- **All of it**: `node tools/electron.mjs build` once, then `node tools/electron.mjs check [names]`, side by side and about a minute long; `pack` puts in a changed window without building the core again. The names are the files in `tools/electron/checks`: `chat`, `afar` (the sessions of a paired device), `files` (the tree, a file saved, one Claude opens, unsaved text after a restart), `window` (tray, icons, title bar, dropped files, the picker), `signins`, `fromchrome` (a real Chrome without a window, with a profile of its own), `moved` (the first start beside what the Tauri window left, which `old-window.cjs` writes), `takeover` (a window in the place of an older one, drawn and heard), `pages`, `downloads`, `claude`, `pictures` (Claude's screenshots with the window covered, minimised or in the tray, and another tab or session in front), `devtools`, `inplace` (an update of the interface inside the running window, with a page, a video and a pop-up open), `program` (the window's program swapped under everything a page can hold, typed through and filmed, and back when one does not start or fails at once), `swaps` (50 programs one after another leave no listeners, threads, handles or memory), `carried` (what pages hand to the next window, and what a pressed Update waits for), `noblink` (films an update that replaces the window; `FERESA_KEEP_FRAMES=<folder>` keeps the pictures) and `update` (with a new core, of the window alone, and back when a window or a core does not start).
- **Pages through an update**: `node tools/update-e2e.mjs` ("Updating").
- **Speed**: `node tools/electron.mjs measure [runs]` times the window's start and typing, with its memory and size.
- **The fast downloader's gain**: `cargo test -p feresa-shell faster_where_each_connection_is_limited -- --ignored --nocapture`, about 40 seconds.

## Moving between devices

What moves and what does not is in `docs/decisions.md` §20. Both devices need the same build of Feresa, and Claude Code installed and signed in there.

1. **Set the Wi-Fi to Private on both**: Windows Settings, Network & internet, Wi-Fi, the network's properties, Private network. On a Public one Windows hides the devices from each other.
2. **Pair them once**: press the devices icon at the foot of the sidebar, then **Pair a device**, on both within two minutes. The first time, Windows asks whether Feresa may use the network: tick private networks and allow it. When it was refused, Windows Security, Firewall & network protection, "Allow an app through firewall" lists `feresa-core.exe`; tick Private there.
3. Pick the other device on one of them, check that both show the same six digits, and confirm on both.
4. When it does not show up, check steps 1 and 2 on both devices, then type the address the other one's Devices page shows. Some routers keep Wi-Fi devices apart ("AP isolation", "guest network"); then the two cannot talk.

To move a session, tell its Claude "move to the laptop", or right-click it and pick **Move to…**. Leave this device on until the card says it can be shut down.

To run only a session's heavy builds and tests there (`docs/decisions.md` §21), tell its Claude "run the tests on the laptop". Once this PC is full, the next heavy command goes there by itself. The build tools have to be installed on that device, and it needs 12 GB of free disk. By hand, in a project's folder: `D:\Apps\Dev\Feresa\feresa-core.exe on Laptop -- cargo test`.

A device's key is `device.key` in its data folder. Without that file the core opens nothing on the network; deleting it means pairing again. What a move sends or receives waits in `outgoing` and `incoming` in the data folder and goes when the move ends.

`node tools/move-e2e.mjs [--no-build]` checks it on one PC: two debug cores, each with its own data, backups, project and fake `claude` in scratch folders under `%TEMP%`, paired by address over 127.0.0.1. A worktree session moves there and back with a commit, staged, unstaged and new files, an ignored `.env` and its chat; after each move only one of the two runs it, and the chat goes on in the same conversation, at the end with the other core gone. It also checks that a core which never paired has no UDP socket, and that a paired one at rest reaches nothing outside 127.0.0.1 and stays under 0.2 % CPU over 20 s. It opens no window and ends only what it started. The last run took 46 s after the build, the two moves 5 and 7 s, each Quit about 0.1 s. Finding devices on the Wi-Fi and the firewall question are left to the owner's hand check below.

The laptop's sessions are in the PC's sidebar, and the other way around (`docs/decisions.md` §24). `node tools/electron.mjs check afar` tries that with a real window and a second core as the laptop: a chat, a permission, a terminal and the changes from afar, a new session there from each copy, a project sent along, and the laptop off and back; its pictures are `target\trial\afar-*.png`. In the browser, the dev page with `?afar` has a made-up laptop.

## The iPhone app

SwiftUI in `ios/` (an XcodeGen project), over a Rust library, `crates/phone`, that holds the link and what is saved. What the phone and the PC say to each other is `crates/phone-protocol`: it only grows, so a phone and a PC of different ages still talk.

- `python scripts/mac.py sim [screen ...]` builds it on the Mac and leaves pictures of its screens, with made-up content, in `ios/build/`. `phone` installs the development app on the iPhone, `build` does the same without installing, `stop` shuts the simulator down.
- `mac.py sim --chats [N]` opens long made-up chats N times each (saved, late, streaming, from a notification) and fails when one does not stand at its end, or moves while older rows load.
- `mac.py sim --home` scrolls Home to its end and back, checks that its title stays and that the section's name follows, and films it (`ios/build/home.mp4`).
- `mac.py sim --files` has a made-up picture go into Photos, opens it, and sends it back by the picker and by the share button of Photos.
- `mac.py sim --pc-files CODE FOLDER` does it with a real core: `cargo test -p feresa-core --test phone files::a_picture_goes_to_the_app -- --ignored --nocapture` prints the code and the folder, sends a picture and waits for it to come back the same.
- The development app is `com.kaichuan.feresa.dev`, beside the daily one, with a pairing of its own. Its four profiles are on the Mac; no key, team or device id is in the repo.
- A PC with no paired phone opens no link, looks nothing up and may sleep. `FERESA_PHONE_NET=local` keeps a debug core's link on this PC, and `off` closes it.
- Notifications need the owner's Apple push key (`.p8`), chosen on the Phone page. It is kept in `phone.keys` in the data folder with the link's own keys, readable only by this Windows account.
- The app logs what it does, and the log goes to the paired PC by itself on the same Wi-Fi. A session reads it with the `phone_log` tool, by time, level, part and words. In Swift `logLine("chat", "...")` writes a line, in the Rust library `state.note(...)`; the extensions write theirs with `Common.note`, which the app takes along when it next runs. Ids, sizes, times and states only.
- The simulator has no camera and no pushes. `mac.py sim --pair "<code>"` pairs it with a PC by the code's text, allows the first command that waits in a session named "Count for the phone" and opens its chat, by taps, with a picture of each step (`ios/Check`).

## The simulator tab

`apps/desktop/electron/simulator` holds the Mac's side: `run.sh` goes down the SSH connection, builds `simulator.m` there when it changed, starts the simulator and ends with it. It needs the Mac's `~/.mac-dev/bin/mac-run` and Xcode.

`watch.sh` runs there while a session's command is connected to the Mac, and says which simulator each connection uses (`crates/core/src/programs/mac.rs` finds the connections). Claude's tools go the way of the browser's: `simulator.use`, `simulator.asked`, then `apps/desktop/src/simulator/claude.ts`, over what it shares with the browser in `browser/works.ts`.

By hand, in a dev app: + menu, "Simulator", pick one, and wait until its home screen has icons. Tap an app, scroll, swipe up from the bottom, type in the search, turn it, and close the tab; `xcrun simctl list devices booted` on the Mac then no longer lists it. After a new Xcode, do this first.

## SSH host tabs

- **The core**, `crates/core/src/ssh`: `settings.rs` reads which hosts there are, `sftp.rs` speaks SFTP over the pipes of `ssh -s <host> sftp`, `transfers.rs` saves and sends, and `shell.rs` has the line a host's shell starts with, which sends its folder to the window as an escape sequence.
- **The interface**, `apps/desktop/src/ssh`. `npm run dev` shows it with made-up hosts.
- A debug core never reads the owner's SSH settings: it takes `ssh\config` in its data folder, or the file `FERESA_SSH_CONFIG` names, and saves to `downloads` in its data folder. Its tests use the `sftp-server.exe` that comes with Git in place of a host.

## The Screen tab

- **On the device whose screen it is**, `crates/screen`: `feresa-core screen-install <ids>` (as an administrator) copies the program to `%ProgramFiles%\Feresa Screen`, trusts the certificate of the display's driver, adds the driver and starts the service `FeresaScreen`. The service takes one sealed connection at a time (`seal.rs`) and starts `screen-agent` at the screen, which makes the display, takes and encodes the pictures and presses the keys. `service.log` and `setup.log` are in that folder. `feresa-core screen-remove`, as an administrator, takes all of it out.
- **The display** is our own driver, `drivers/screen/driver.cpp`. The built and signed files are in `drivers/screen/package`, so a build of Feresa needs no driver kit. After a change, run `build.ps1 -Out <folder> -Version <higher>` and copy its package there; it needs Microsoft's driver kit (`D:\Apps\Dev\WDK`). Each build makes a certificate of its own and deletes its key.
- **The way there**: the window connects to its own core at `/screen/<device id>`, and the two cores pass the sealed bytes on (`crates/core/src/devices/screen.rs`). `PART_VERSION` in `crates/screen` goes up when what the two sides say changes; the tab then offers to set the device up again.
- **The interface**, `apps/desktop/src/screen`.
- **Windows and the new display**: Windows first shows the device's own screen on it too, as a duplicate, under the name of the own one. `display.rs` switches that over and asks for the name again each time, as it is another one then. A program that a session runs on another device is on a desktop nobody sees, so a window to film there has to be started by Explorer.
- **Measured** between the PC and the laptop on the home network, at 2560×1440 and 155 Hz: 155 pictures a second, every one of 952 redraws in a row arrived, 8 to 12 ms from the picture taken to the word that it was shown, text of 11 px sharp to the pixel, 2 s from opening to the first picture.

## Checks

Every pull request and push to `main` runs fmt, typecheck, `npm test`, clippy and `cargo test` on GitHub Actions (`.github/workflows/ci.yml`, Windows, 2 to 7 minutes; docs-only changes are skipped). Its 20 jobs run side by side, and `CI passed` is the one that says whether all of them did. They start from caches only `.github/workflows/ci-cache.yml` writes, after a push to `main`; cargo still rebuilds what a change touched, and every test runs every time. `tools/ci/rust-tests.mjs` holds which runner takes which Rust tests: a new test file or crate is taken by itself, and `--shuffle` runs them in random order. A test program still running after 5 minutes is stopped, and the log names the tests that hung; a job is stopped after 10, and `tools/ci/wait.ps1` runs it once more on another runner. Every night `.github/workflows/nightly.yml` repeats each share of them on a busy machine for 12 minutes, to find a test that fails now and then; it holds nothing up, and opens an issue with what failed. A pull request, or a push straight to `main`, also gets a `repeat` job for each share whose Rust tests it adds or edits: it runs only those, up to 20 times or 2 minutes, on a busy machine. `node tools/ci/rust-tests.mjs changed origin/main` lists them. `node tools/ci-bench.mjs times` shows how long the runs take, and `tests <run> [run]` compares two runs test by test. The measured checks and the window's own (`tools/electron/checks`) run only on this PC. The last full local run is below; for a change, run only the checks it touches and leave the rest to CI.

| Check | Command | Result |
|---|---|---|
| Rust tests | `cargo test --workspace` | all pass on GitHub Actions |
| Lints and format | `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` | clean |
| Interface tests | `npm test` in `apps\desktop` | 965 pass |
| Types | `npm run typecheck` | clean |
| Measured checks (headless browser) | `npm run measure` | 271 pass, 4 miss with the PC about a third busy: the 2,000-item chat at every scale, which `main` misses beside it too (below); one file at a time, about 4 minutes |

Measured numbers from the last runs, at 100 to 175 % display scale:

| Measure | Limit | Today |
|---|---|---|
| New session to a focused message box | < 150 ms | 8 ms |
| Send on the start page to the message in the new chat | ≤ 2 frames, then on every frame | the first frame |
| Typing while 200 deltas a second stream | median ≤ 16 ms, worst ≤ 50 ms | median 5 to 6 ms, worst 7 to 9 ms |
| 200 KB paste, then typing | paste ≤ 200 ms; keys median ≤ 16 ms, worst ≤ 50 ms | paste 80 to 83 ms, keys median 7 ms; beside a build at 100 % CPU, 190 ms and a median of 17 ms (a miss) |
| 2,000-item chat, last item painted | median of 7 first opens, each on a fresh page, < 60 ms | 54 to 55 ms on a quiet PC; 57 to 66 ms with other work running, a miss: thin room |
| One more word on a 100 KB reply, median frame | prose < 16 ms, code < 20, a list < 60, a table < 200 | 7, 10.9, 30.1 and 121.8 ms; script is 1 to 2 ms of it, the rest Chromium's style, layout and paint |
| Switching sessions | message box still, same size, on 15 frames | passes |
| Typing beside a terminal taking 2 MB of output | median ≤ 16 ms, worst ≤ 50 ms | median 4 to 5 ms, worst 42 to 48 ms: one of the first keys on a fresh page waits on a 70 to 80 ms frame; thin room |
| Switching between long and short chats (sessions and tabs) | the chat left, then the next one at its end, no frame between; snapshot to painted < 60 ms | passes; 3 to 12 ms, and 33 to 37 ms for the first long-to-short switch in a fresh browser |
| The start page and the GitHub page opened from a chat with the right panel, and the chat after | nothing moves from the first frame to 600 ms later; the panel open on the first frame back | passes |

The files run one at a time, and a second `npm run measure` on the PC waits for the first to end (`tests/measure/lock.ts`; decisions §5). The last full run, at 32 % CPU on average, missed only the 2,000-item chat, at every scale (medians 64 to 65 ms), and so did the build before it: that is the PC's load. A run on a quiet PC is still to be done. On 2026-12-25, with the PC at some 10 % CPU and the run started from a chat in Feresa, the 2,000-item chat took 96 to 139 ms and 10 to 15 of the layout checks missed by a fraction of a pixel, with the drawing code of the build before just the same.

The core with 60 sessions, a 393 MB database and a folder of 20,000 files (`crates/core/tests/speed.rs`, by hand, no limits):

| Measure | Median |
|---|---|
| Start until the window is let in | 7.9 ms |
| Listing the sessions, also during a backup | 0.6 ms |
| First open of a chat of 2,000 items, of 20,000 | 7.9 ms, 69 ms |
| A key in the file picker | 0.8 ms; the first one, which lists the folder, 19 ms |
| Stop, which waits for the last backup | 0.8 s |

## Updating

Feresa updates itself without stopping the work where it can. Since the agent helper (`docs/decisions.md` §14), every `claude` process and terminal shell lives in `feresa-helper.exe`, not in the core, so most core updates stop nothing either. Every update that stops nothing goes in without a click; one that has to stop something, or whose new core cannot warm up beside the running one, waits for the Update button (`waiting` in `apps/desktop/src/state/update.ts`).

1. Stage a new build: `tools\update.ps1` (or `tools\update.ps1 -DataDir <folder>` for another data folder). With `-AfterCI` it stages only once CI has passed on the commit checked out, running failed jobs once more (`tools/ci/wait.ps1`); for a docs-only commit, which gets no CI, the one before it counts. It builds the release app into `target\next`, so the running build is never touched, puts the Electron window into `%LOCALAPPDATA%\Feresa\window\<name>` (files it shares with a build already there are hard links), and copies `feresa.exe`, `feresa-core.exe`, `feresa-helper.exe` and `manifest.json` into `%LOCALAPPDATA%\Feresa\update`. It stops nothing.
2. Within a minute the window sees the staged build; one staged before Feresa starts is judged once the window has reached its core, since only a running core says what can be handed over. There are three kinds of update:
   - **Window only** (the staged core program is byte for byte the installed one, and the running core speaks the same protocol and database version). The window puts it in by itself, with no notice before: once it has had no key or pointer input for 5 s while in front, or 1 s after the last input while behind another window, minimised or in the tray, and never while a menu, dialog or picker is open, a button is held, files are dragged over it, an answer or plan feedback is typed but unsent, a queued message is open for editing in any chat, a session is being deleted, or a notice is still up, one from the browser included. How it goes in is below ("The window itself"). The session, tab, drafts, panel and sidebar come back as they were. If it fails before the old window went, that one stays, says why, and offers Update, which then relaunches the plain way; when the new window does not show within 30 s, the launcher puts the `feresa.exe` before it back and starts that.
   - **Core, handed over** (the core changed, the running core's children are in a helper, and the staged core speaks the running helper's protocol). It goes in by itself, as described under "The core's switch" below, or with the Update button when that is not possible, with no dialog unless a session is moving; a move is called off by it, or the update waits until the other device has the session. The old core saves each chat's place and leaves its children to the helper; the new core rebuilds each chat from the agent's recorded output. Agents keep streaming, questions stay open and terminals keep their shells. A send made in that gap waits and goes once the new core answers.
   - **Core, restarted** (anything else that changes the core: the update that first brings the helper, a core running without a helper, or a staged core that cannot talk to the running helper). The window shows the same Update button, and the tray menu has "Update Feresa". Update first lists what is running ("2 agents working, 1 terminal"), then "Update and restart" restarts the core; when something runs it also offers "Update when nothing is running", which waits until no agent or terminal runs and then goes in by itself. Cut-off turns carry on by themselves; terminals come back with their history and a fresh shell.
3. **The window itself** goes one of two ways, whatever the kind above:
   - **In place**, when the staged window differs only in the interface (`resources/app/page`) or the window's program (`resources/app/code`): the file `whole` in each `window\<name>` is a hash of everything else. The interface hands over what it holds (`carry` in `apps/desktop/src/shell/carry.ts`; what changes its shape gets a new name), and the new one starts in the same document, over a picture of the old (`shell/inPlace.ts`). Web pages lie beside it in that document and never notice. If it does not start, the old interface goes on and the programs are put back.
     The program is `code.cjs` and the native module beside it. The starter (`electron/main.ts`) stays with the window: in one go it has the running program write down what it holds (`keep`, the types in `electron/kept.ts`), ends it and starts the next with that. What a program starts or listens to belongs to its `Life` (`electron/life.ts`), which ends with it. A download goes on in the native module it began in. A program that throws while starting, or within 500 ms, gives its place back.
     Each program has a native module of its own, copied into `electron\code` of the data folder when its file is one that this window has loaded before. What one program leaves for the next is in the files under `LASTING` in `tools/electron/pack.mjs`; a build in which one of them changed has another `whole` and replaces the window, so a new program never reads a shape it does not know.
   - **Replaced**, when anything else differs: Electron, the starter, the preload script or a file of `LASTING`. Two Electron windows cannot share their data, so the new `feresa.exe` (`crates/launcher`) first puts a still picture of the old window in its place and waits for that one to go; the new window draws straight behind the picture, which goes once it is drawn. The pages get up to 3 s to hand over what they hold, in `browser\carried`, encrypted for the owner's Windows account; what cannot be handed over, or written down, holds the update (`holds` in `electron/pages/page.ts`, `docs/decisions.md` §14).
4. Afterwards the window reads "Updated, nothing was stopped" when nothing was stopped, or "Feresa updated." otherwise. After a hand-over the new core says which (`core.taken_back`), once it has taken back every agent and shell or had to end one; `logs\core.log` in the data folder says why it ended one. Taking an agent back needs no installed Claude Code, which may be updating or slow to answer just then, and a build that words a line to Claude differently still takes the agent back. The message stays until it has been in front for 5 s.

**The core's switch** (`crates/core/src/next`, `crates/shell/src/next_core.rs`, `changeOver` in `apps/desktop/src/client/ws.ts`). Once the programs are swapped, the window starts the new core with `--next`. That one reads the data, asks the running core for the same and compares (`compare.rs`), opens its port, finds Claude Code and says so in `next.json`; it has 45 s. The window connects to it at once, which the port's own queue holds, and asks the running core for `core.handover` with its process id. That core waits up to 3 s for a moment with no request running, saves, lets go of `core.lock` and the new one begins. What the window asks meanwhile waits and goes to the new core in the order it was asked.
   - Each core takes the next number in the table `core_turn` when it begins, and every commit checks it (`store/turn.rs`), so a core that has handed over cannot write any more, whatever it still does.
   - The core before stays as a spare for 3 minutes. When the new one ends or has not begun after 20 s, it takes the lock back and goes on in the same process, with `went_back` in `core.json`; the window then puts its program back. A core that speaks another protocol is not switched to this way, as the window could not go back from it: such an update waits for the button. A database that a newer core has already taken steps in is no hindrance: the steps after `ONLY_ADDED_SINCE` (`store/migrations.rs`, kept in the database's `application_id`) only add to it, which a test checks.
   - When the running core has had no such moment, the update is taken out again and tried 30 s later. When the new core reads the data differently, closes or does not get ready, it is taken out and the button shows; `logs\core.log` says what differs.
   - The running core must know this too, which its `core.json` tells: the first update that brings it still needs the click.
   - Debug builds play a bad version with `FERESA_NEXT_FAULT` = `silent`, `differs` or `crash`.

**On the laptop.** The PC's core looks every minute for a newer build, staged or installed, and sends it to each paired laptop (`crates/core/src/updates`, `docs/decisions.md` §14). The laptop puts it together in `update.incoming` in its data folder, then stages it in `update` with `sent_from` in the manifest, and its window puts it in once nothing works there. The Devices page on the PC says how that goes, and `logs\core.log` on both says why one did not get there. The laptop needs a version that knows this first, put in by hand once.

Before any core update the new core backs up the database; when it cannot, or the data folder has no `feresa.db`, the update stops and changes nothing. An update that is tried again within the hour is not backed up again.

**A changed helper** goes in with the core (`crates/helper/src/engine/pass.rs`, `docs/notes/helper-protocol.md`). The new core asks the running helper to hand over: that one starts the new program, passes it every agent, shell and console while they run, and stays as a spare for 10 s, so that it can take them back should the new one die. Nobody reads the agents' output for less than 2 ms, and nothing of it is lost. When that cannot be done, or the running helper is too old for it, both run side by side: the old one keeps its agents and shells until they end, new ones start in the new one (`helper-2.json`), and it then takes the main name. `logs\helper.log` says which it was.

Each running program is renamed to `.old.exe` and the new one moved into its place; the old files are deleted only once the new window has reached its core. If any step fails, the old programs are put back and the error says what state things are in; when a new core fails to start before it touched the database, the old one goes back and the window says "The update did not work, so Feresa went back to the version before. Nothing was stopped." A build staged before the one installed, or one whose core speaks an older protocol or knows fewer database versions, is never offered. The first check goes by when each build was staged, not how old its code is, so an older branch staged later is stopped only by the protocol and database checks. A core whose code did not change is not rebuilt, so its bytes match and the update is window-only; the first update after a hand build into `target\release` restarts the core once. `tools\update.ps1 -Dev` stages Feresa Dev instead.

**Claude Code's own updates.** A release core keeps the installed Claude Code on its newest release (`docs/decisions.md` §4): it checks when it starts, when the window connects and hourly, and runs Claude Code's own updater, with its output in `logs\claude-update.log` in the data folder. Debug builds never touch the installed Claude Code; the core's tests play the releases and the updater themselves.

**The helper's own rules.** One helper runs per data folder, two while an older one still has agents. It starts with the first core and only talks to `feresa-core.exe` from its own folder. A core that vanishes (crashed, killed, or stopped with Ctrl+C) is started again by the helper after 1 s, at most 3 times; with no core for 30 minutes the helper ends everything and exits. Quit ends the agents, the terminals and the helper in about a second; an agent with messages it has not started on gets up to 2 s first. Closing the window ends nothing. When the helper cannot start, the core runs the agents itself, and its next update restarts them. A core that cannot reach a helper that still runs, after a second try when the helper was only slow, ends it and its agents first, then starts a new one and resumes the chats there, so no chat ever has two agents (without a readable `helper.json` it finds the helper through its pipe); if it cannot end that helper, the core does not start and `logs` in the data folder says why.

**Checking it end to end.** `node tools/update-e2e.mjs [--no-build]` runs an update that replaces the window alone, with pages open and text typed in one, and a core update beside a helper, each staged while Feresa runs and before it starts. `node tools/helper-e2e.mjs [--no-build]` runs a core update and a killed core while a turn streams, a background agent runs and a terminal is busy, then Quit. `node tools/core-switch-e2e.mjs [--no-build] [--swaps N]` changes the core alone, 8 times or N, while a chat and a terminal count and something is typed, then a new helper with it, messages sent meanwhile and the three kinds of bad version (`--only` picks one). All build Feresa Dev into `target\next`, use only scratch folders under `%TEMP%` and the fake `claude`, run beside the owner's Feresa, lie off the screen without a sound, and kill only processes they started. What they share is in `tools/e2e-lib.mjs`. Measured on a debug build: the screen stood still for a median 1359 ms over 5 updates (the limit is 2700 ms) and at most about 560 ms around a killed core; everything was gone about 1 s after Quit; the helper uses 1.6 MB at rest; the first word came in 7.0 ms through the helper against 6.7 ms without it.

## What is next

1. **The owner's hand checks**, where not done yet.
   - The PC and the laptop on the home Wi-Fi (§20): pair them, with the firewall question; move a scratch project with real Claude Code; shut the PC down once the card says so, and see the laptop carry on; move it back. While connected, look at the core's UDP traffic (Resource Monitor, Network): every remote address must be on the local network. If the Wi-Fi keeps the two apart, the relay on the VPS is next.
   - The first version sent to the laptop (§14): its line on the Devices page while it is sent and while it waits, that it goes in there by itself, and once more with the laptop off when it is staged.
   - Files sent to the laptop from the Devices page (§26): a project's `.env`, changed here and then on both, with the old one in the laptop's Recycle Bin, and a large file to a folder there with Cancel in the middle. Both devices need the update first.
   - The Screen tab (§27): its sound in the tab; "Save a picture"; the clipboard both ways, and a password copied from a password manager, which must stay here; Claude opening and using the screen; the tab once more after the laptop slept, and after unpairing.
   - A build sent to the laptop, with the strip over the message box: its load, the count, Stop, and the Wi-Fi turned off in the middle (§21). Both devices need the update first.
   - The Electron window's first start after the update that brings it: the sessions, drafts and settings are there, sites are still signed in, and the picture that stands in for the window looks right on the screen.
   - The real tray icon and Windows notifications, and the tray and taskbar logo turning white and back when the taskbar is switched to dark and light in Settings, Personalization, Colors (decisions §7), with Feresa pinned to the taskbar and not pinned.
   - Approving a skill from its card (§22), once the new lock is in place: the Windows prompt in front of the window, the skill in a new session, and its refusal after one of its files was edited.
   - Right-click "Open link in new window" on a link in a chat, and dragging a link out.
   - The iPhone app: scanning the code, the card on the lock screen and in the Dynamic Island, Allow and Deny behind Face ID, a notification with the card turned off, and all of it on mobile data with the app closed. A message left with Feresa on the PC quit, which goes by itself, once, when Feresa is started again with the app closed (§16); a new session started from the phone, from an issue too. Files both ways (§26): the progress card with the phone locked, a picture that comes into Photos, the notification for files that wait with Feresa closed, and Share from another app.
   - GitHub: ticking three issues and starting them both ways (one session each, one for all).
   - The browser, where a check cannot use the real mouse or a real answer from Windows: a click in a page moves the keyboard there and closes an open menu; a middle click opens behind; the page has the keyboard again when Feresa comes back to the front; a quick tap in the address box keeps it there. The camera and microphone questions, "Save as", Keep or Delete for a program Windows does not know, and opening a downloaded file and a link to another program. Dragging a link or a picture out of a local page into Explorer.
   - An SSH host tab on the VPS (§16): the mark following `cd`, the arrow, a file dropped on a folder and one saved.
   - Cookies from Chrome (§19), in the owner's own Chrome: follow the three steps of its menu entry, press the logo, then open a site you are signed in to there.
2. **Everything else is in GitHub issues** (`gh issue list`): planned features, known bugs and rare cases left for later.
