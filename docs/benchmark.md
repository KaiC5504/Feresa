# Feresa beside the other apps

Feresa, Claude Code alone, Orca, T3 Code and emdash on the owner's PC, by the tests of [ADEMark](https://ademark.dev), whose own harness runs on a Mac only. The targets are in `docs/decisions.md` §5.

@@RESULTS@@

## How it is measured

- **The same for all**: the installed Claude Code runs in every app, but a server on this PC (`tools/bench/replay.mjs`) answers in the model's place, at 80 tokens a second as ADEMark's does. No run costs tokens. Every app has a home folder of its own with one project and its own defaults.
- **Out of the way**: the apps run on a Windows desktop of their own (`tools/bench/host.ps1`), where they draw at the monitor's full rate (155 Hz) but nobody sees them and none takes the front. All programs of a run are in one job, which is what is counted and what ends with it.
- **Cold start**: from starting the program until a typed key shows in the message box, with nothing of the app running. Windows' file cache stays warm, as emptying it needs admin rights and would slow the owner's work. **Relaunch**: the same after the window was closed, with what the app keeps in the background still there. Eight rounds, the apps in turn.
- **New session**: from the key or click until the old chat is gone and an empty message box is there. **First word**: from Enter until the answer's first word is drawn, in a chat that has already answered.
- **Typing**: 40 keys, about 4 a second, then 60 more while five chats stream, each from the key until the page has drawn it.
- **Long chat**: 1,000 messages sent through the app and their answers, opened from a short chat. "First" is the first time after a start.
- **Memory** is the private working set, what Task Manager shows. **CPU** is in per cent of one core. "Without Claude" leaves out `claude.exe` and what it started.
- **Agent killed**: `claude.exe` is ended 5 s into an answer, and the app has 60 s to go on by itself. **Network cut**: the server is gone for 30 s. **Follow-ups**: three messages sent while an answer streams.

What to keep in mind:

- The end of a time is the page's own frame, not the light on the monitor, which comes a frame or two later for every app. Claude Code alone is read from its terminal's text, so a terminal's own drawing is not in its numbers.
- emdash shows Claude Code's own terminal by default, the others a chat of their own.
- Feresa is this repository's optimised build, started without the small launcher the installed one has.
- Everything ran at Windows' lower priority, which Feresa gives what its chats start.

## Running it again

1. Unpack each app's Windows installer with 7-Zip into `target/bench/apps/<orca|t3code|emdash>`, and rename `resources/app-update.yml` there, or the app updates itself. Set the versions in `tools/bench/apps`.
2. `npm i node-pty@1 @xterm/headless@5` in `target/bench/pty`.
3. `node tools/electron.mjs build`, then `node tools/bench.mjs` with `prepare`, `long`, `start`, `chat`, `trouble` and `open`, and `table` for the numbers. It takes about two hours. The top of `tools/bench.mjs` says what each does.

An app that changed its page needs its file in `tools/bench/apps` looked at (`README.md` there). Orca and T3 Code point their link types (`orca://`, `t3code://`) at the copy in `target/bench`.
