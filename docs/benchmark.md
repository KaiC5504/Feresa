# Feresa beside the other apps

Feresa, Claude Code alone, Orca, T3 Code and emdash on the owner's PC, by the tests of [ADEMark](https://ademark.dev), whose own harness runs on a Mac only. The targets are in `docs/decisions.md` §5.

## Results

29 December 2026, Ryzen 9 5900X, Windows 11, a 155 Hz screen. Feresa at `20bb216b`, Claude Code 2.1.358, Orca 1.4.325, T3 Code 0.1.18, emdash 1.2.29.

| Test | Feresa | Claude Code alone | Orca | T3 Code | emdash |
|---|---|---|---|---|---|
| Cold start | 482 ms | 220 ms | 3.22 s | 2.53 s | 6.20 s |
| Relaunch | 461 ms | 221 ms | 3.38 s | 2.53 s | 5.88 s |
| New session | 5.3 ms | 16.1 ms | 142 ms | 46 ms | 600 ms |
| First word, Enter to screen | 87 ms | 71 ms | 726 ms | 185 ms | 584 ms |
| · Enter to Claude's request | 67 ms | 61 ms | 285 ms | 113 ms | 540 ms |
| · answer to screen | 20 ms | 10.1 ms | 443 ms | 67 ms | 42 ms |
| First message of a new chat | 618 ms | not measured | 1.47 s | 1.06 s | 706 ms |
| Typing, median | 2.5 ms | 1.4 ms | 6.4 ms | 5.2 ms | 21 ms |
| Typing, p95 | 7.2 ms | 1.8 ms | 10.2 ms | 7.1 ms | 23 ms |
| Typing while 5 stream, median | 7.3 ms | 1.4 ms | 9.3 ms | 6.3 ms | 23 ms |
| Typing while 5 stream, p95 | 9.9 ms | 17.8 ms | 13.6 ms | 9.0 ms | 30 ms |
| Long chat, first open | 33 ms | not measured | 166 ms | 125 ms | 188 ms |
| Long chat, switched back to | 31 ms | not measured | 79 ms | 71 ms | 95 ms |
| Memory at rest, without Claude | 137 MB | – | 597 MB | 474 MB | 1416 MB |
| Memory at rest, all | 180 MB | 47 MB | 635 MB | 516 MB | 1505 MB |
| Idle CPU, without Claude | 8 % | – | 4 % | 3 % | 6 % |
| Idle CPU, all | 8 % | 0.1 % | 5 % | 3 % | 6 % |
| Memory while 5 stream, without Claude, p95 | 203 MB | – | 832 MB | 654 MB | 1701 MB |
| Memory while 5 stream, all, p95 | 631 MB | 238 MB | 1249 MB | 1115 MB | 2724 MB |
| CPU while 5 stream, without Claude | 102 % | – | 78 % | 32 % | 139 % |
| Per extra chat, without Claude | 0.7 MB | – | 11 MB | 2.3 MB | 10 MB |
| Per extra chat, all | 0.4 MB | 48 MB | 48 MB | 41 MB | 63 MB |
| Follow-ups that arrived | 3 of 3 | 3 of 3 | 3 of 3 | 3 of 3 | 3 of 3 |
| Message box locked | never | never | never | never | never |
| Agent killed | goes on | stops | stops | stops | stops |
| Network cut for 30 s | goes on | goes on | goes on | goes on | goes on |

The PC's processor was 6 % busy at the median before a test, 21 % at the 95th percentile.

Against the targets:

| Target | Feresa | |
|---|---|---|
| Cold start and relaunch faster than every app here, and than 1.50 s and 0.57 s | 0.48 s, 0.46 s | met |
| New session under 150 ms | 5 ms | met |
| First word no slower than Claude Code alone | 87 ms against 71 ms | missed (#321) |
| Typing while 5 stream under 45 ms | 10 ms at the 95th percentile | met |
| Typing never above Claude Code alone | 7 ms against 1 ms at the median, 10 ms against 18 ms at the 95th percentile | open: its terminal's drawing is not counted |
| A chat of 2,000 messages under 60 ms | 33 ms | met |
| Idle CPU under 0.2 % | 8 %; 0.26 % on a quiet PC once Feresa is left alone for a minute, 0.4 to 0.6 % on a busy one (`node tools/electron.mjs rest 60`, a test of its own) | just missed (#366): before that minute is over, each new reading of the load redraws the window every 2 s |
| Under 3 MB for each extra chat | 0.7 MB | met |
| Lighter than every web-built app | 137 MB, the next one 474 MB | met |
| Agent killed, network cut: goes on by itself | both; after a kill it is the only one that does | met |
| Every follow-up arrives, the box never locks | 3 of 3, never | met |

No target covers it, but the CPU while chats stream was high too: about one core, most of it for the stars that twinkle beside working sessions. Since #320 it is 17 to 26 %, against 87 % before in the same short run (five chats streaming for 15 s, twelve stars), and 6 % with the stars standing still. The light on a pull request's running checks and the pulsar of what runs were the same (#363): in headless Chrome with one light, the window took 34 % of a core and takes 5 %, with five pulsars 17 % and 6 %, against 2 % with everything still. A skill's review mark took 20 to 36 % and takes 13 %, and two sizes a dialog still works out 55 to 70 % and 12 % (#391), on a busy PC, against 3 % with everything still.

## Beside ADEMark's own table

Feresa is not listed on [ademark.dev](https://ademark.dev). Its numbers from here beside the best app there (3 to 5 December 2026):

| Test | Feresa here | Best there |
|---|---|---|
| Cold start | 0.48 s | 1.50 s, super.engineering |
| Relaunch | 0.46 s | 0.57 s, super.engineering |
| New session | 5 ms | 166 ms, emdash |
| First word | 87 ms | 244 ms, Orca |
| Typing while chats stream, p95 | 10 ms | 45 ms, Paseo |
| Long chat | 33 ms | 59 ms, super.engineering |
| Memory while 5 stream, all | 631 MB | 824 MB, super.engineering |
| Per extra chat, all | 0.4 MB | 2.6 MB, Diri |
| Memory at rest, all | 180 MB | 119 MB, super.engineering |
| Idle CPU | 8 % | 0.16 %, super.engineering |
| Tokens for "hi", and for a real prompt | not measured | 19.5K and 67.0K, Paseo |

This is no placing. ADEMark ran on a Mac (M5 Pro) and reads the screen, while the times here end at the page's own frame, and Windows counts memory in another way. The starts compare best: Orca took 3.22 s here and 3.59 s there, T3 Code 2.53 s and 3.13 s. Typing, the first word and memory of the same apps differ several times over between the two, so Feresa's lead there may be smaller. A real placing needs Feresa on a Mac, run with ADEMark's own tool.

## How it is measured

- **The same for all**: the installed Claude Code runs in every app, but a server on this PC (`tools/bench/replay.mjs`) answers in the model's place, at a steady 60 to 80 tokens a second. No run costs tokens. Every app has a home folder of its own with one project and its own defaults.
- **Out of the way**: the apps run on a Windows desktop of their own (`tools/bench/host.ps1`), where they draw at the monitor's full rate (155 Hz) but nobody sees them and none takes the front. All programs of a run are in one job, which is what is counted and what ends with it.
- **Cold start**: from starting the program until a typed key shows in the message box, with nothing of the app running. Windows' file cache stays warm, as emptying it needs admin rights and would slow the owner's work. **Relaunch**: the same after the window was closed, with what the app keeps in the background still there. Feresa and emdash stay in the tray when their window is closed, so for them the window's program is ended and started again. Eight rounds, the apps in turn.
- **New session**: from the key or click until the old chat is gone and an empty message box is there. **First word**: from Enter until the answer's first word is drawn, in a chat that has already answered.
- **Typing**: 40 keys, about 4 a second, then 60 more while five chats stream, each from the key until the page has drawn it.
- **Long chat**: 1,000 messages sent through the app and their answers, opened from a short chat. "First" is the first time after a start.
- **Memory** is the private working set, what Task Manager shows. **CPU** is in per cent of one core. "Without Claude" leaves out `claude.exe` and what it started. A program that came or went during a CPU test is not counted in it. The five streaming chats come after some 15 others in the same app, which stay open.
- **Agent killed**: `claude.exe` is ended 5 s into an answer, and the app has 60 s to go on by itself. **Network cut**: the server is gone for 30 s. **Follow-ups**: three messages sent while an answer streams.

What to keep in mind:

- The end of a time is the page's own frame, not the light on the monitor, which comes a frame or two later for every app. Claude Code alone is read from its terminal's text, so a terminal's own drawing is not in its numbers.
- emdash shows Claude Code's own terminal by default, the others a chat of their own.
- Feresa is this repository's optimised build, with its debug checks on and without the small launcher the installed one starts through. Its link to a phone was off, and that to other devices stayed on this PC.
- Everything ran at Windows' lower priority, as it was started from a Feresa chat.
- A difference of a few milliseconds says nothing.

## Running it again

1. Unpack each app's Windows installer with 7-Zip into `target/bench/apps/<orca|t3code|emdash>`, and rename `resources/app-update.yml` there, or the app updates itself. Set the versions in `tools/bench/apps`.
2. `npm i node-pty@1 @xterm/headless@5` in `target/bench/pty`.
3. `node tools/electron.mjs build`. It leaves the window's native module unoptimised: build it once more with `CARGO_TARGET_DIR=target/trial CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo build --release --locked -p feresa-shell-node` and copy `target/trial/release/feresa_shell_node.dll` over `target/trial/electron/resources/app/code/feresa-shell.node`.
4. `node tools/bench.mjs` with `prepare`, `long`, `start`, `chat`, `trouble` and `open`, and `table` for the numbers. It takes about two hours. The top of `tools/bench.mjs` says what each does.

An app that changed its page needs its file in `tools/bench/apps` looked at (`README.md` there). Orca and T3 Code point their link types (`orca://`, `t3code://`) at the copy in `target/bench`.
