<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/logo-white.svg" />
    <img src="docs/icon/feresa-logo.svg" alt="Feresa's logo, a crescent moon ringed by a comet" width="104" />
  </picture>
</p>

<h1 align="center">Feresa</h1>

<p align="center">A quiet, fast home for your coding agents, on Windows and iPhone.</p>

<p align="center">
  <a href="https://github.com/KaiC5504/Feresa/actions/workflows/ci.yml"><img src="https://github.com/KaiC5504/Feresa/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI" /></a>
  <img src="https://img.shields.io/badge/Windows%2011-2e7ab8?style=flat" alt="Runs on Windows 11" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-2e7ab8?style=flat" alt="License: GPL-3.0" /></a>
</p>

<p align="center">
  <a href="#what-you-get"><strong>What you get</strong></a> ·
  <a href="#on-your-iphone">iPhone</a> ·
  <a href="#install">Install</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#developing">Developing</a>
</p>

<p align="center">
  <img src="docs/readme/hero.webp" alt="Feresa with seven sessions in the sidebar and a chat in which Claude fixes a shopping cart, and its iPhone app in front" width="100%" />
</p>

Feresa runs the Claude Code you already have installed and signed in, and puts its chats, worktrees, terminals, changes and GitHub in one window. Start five things at once, see at a glance which one needs you, and answer from your desk or your phone.

It is a personal project, built for its author's own use first, and still early. Claude Code is the only agent for now; Codex is planned.

## What you get

<table>
<tr>
<td width="42%" valign="middle">

### It asks, you answer

Claude's questions, plans and permission prompts come as cards you answer with a click. A yellow moon in the sidebar marks every session that waits for you.

</td>
<td width="58%">
  <img src="docs/readme/question.webp" alt="A question from Claude in Feresa, with two answers to pick from and a field to type another" width="100%" />
</td>
</tr>
<tr>
<td width="42%" valign="middle">

### See what changed

Every session can have its own git worktree and branch, so several agents work side by side. Its changes are one click away, all in one tab.

</td>
<td width="58%">
  <img src="docs/readme/changes.webp" alt="The changes of a session as a diff over three files" width="100%" />
</td>
</tr>
<tr>
<td width="42%" valign="middle">

### GitHub, from issue to merge

Start a session from an issue, or several at once. Claude can also work through the issues you tick by itself, and Feresa merges a pull request once its checks pass.

</td>
<td width="58%">
  <img src="docs/readme/issues.webp" alt="The issues of a project in Feresa, some of them marked as in a session" width="100%" />
</td>
</tr>
<tr>
<td width="42%" valign="middle">

### A browser Claude can use

Web pages open in tabs beside the chat, without ads. Claude can click, type and take pictures in them while you watch.

</td>
<td width="58%">
  <img src="docs/readme/browser.webp" alt="A local web shop open in a browser tab in Feresa, next to the chat's tab" width="100%" />
</td>
</tr>
<tr>
<td width="42%" valign="middle">

### All your computers

Pair your PC and laptop. Move a session from one to the other on the same network, or send a heavy build to the one that is free.

</td>
<td width="58%">
  <img src="docs/readme/devices.webp" alt="The Devices page with a PC, a laptop, a Mac mini and an iPhone" width="100%" />
</td>
</tr>
</table>

**Also in there:**

- **Terminals** in tabs beside the chat, on this PC or an SSH host. They keep their shells when Feresa updates.
- **Files**: each session's folder as a tree, with tabs to edit in.
- **Rewind and fork**: take a chat back to an earlier message, or carry on from there in a new one.
- **Issues without GitHub**: a project with no remote keeps its issues on your PC.
- **Apps in tabs**: Godot's own window, an iOS simulator on a Mac, or the screen of another device.
- **Nothing left behind**: every program a session started is listed, and stops with one click.
- **Updates that stop nothing**: agents and terminals live in a small helper process, so most updates go in while they work.
- **Speed that is measured**: a check fails when a new session takes over 150 ms, or a chat of 2,000 items over 60 ms.

## On your iPhone

<p align="center">
  <img src="docs/readme/iphone.webp" alt="Feresa on the iPhone" width="100%" />
</p>

See what your agents are doing, answer their questions and prompts, chat, and start new sessions. The phone talks straight to your own computers. The app is at an early stage and not in the App Store: you build it yourself on a Mac (see [progress.md](docs/progress.md#the-iphone-app)).

## Your subscription, the official way

Feresa runs your own unmodified `claude` as a child process. You sign in through Claude Code's own login, and Feresa never reads, stores or passes on your credentials. It removes API-key variables from the agent's environment, so turns run on your Claude subscription rather than API billing.

Feresa is not made by, affiliated with or endorsed by Anthropic.

## Install

There is no download yet: you build it once, and later builds go in from inside the app.

You need:

- Windows 11
- Rust 1.100.1 with the MSVC build tools (`rust-toolchain.toml` picks the version)
- Node 24 with npm
- git
- Claude Code installed and signed in
- the GitHub CLI `gh`, signed in, for the GitHub pages

```
git clone https://github.com/KaiC5504/Feresa.git
cd Feresa\apps\desktop
npm install
cd ..\..
tools\update.ps1
tools\install.ps1
```

The release build keeps its data in `%LOCALAPPDATA%\Feresa`, with database backups in `%LOCALAPPDATA%\Feresa Backups`.

`tools\update.ps1` builds everything and puts the window's files into `%LOCALAPPDATA%\Feresa\window`; `tools\install.ps1` copies the three programs to `D:\Apps\Dev\Feresa` (or `-To <folder>`) and adds Feresa to the Start menu. After that, the running app picks up every build that `tools\update.ps1` stages. [progress.md](docs/progress.md#updating) covers updating in full.

## How it works

Three programs sit side by side, so the window and the core can be replaced while your agents keep running:

```mermaid
flowchart LR
  phone["iPhone app"] <--> core
  other["Your other computers"] <--> core
  window["<b>feresa.exe</b><br/>the window"] <--> core["<b>feresa-core.exe</b><br/>sessions, database,<br/>git and GitHub"]
  core <--> helper["<b>feresa-helper.exe</b><br/>holds agents<br/>and terminals"]
  helper --> claude["claude"]
  helper --> shells["your shells"]
```

| Program | Built from |
|---|---|
| `feresa.exe` | `apps/desktop` (Electron, SolidJS), `crates/launcher` |
| `feresa-core.exe` | `crates/core` (Rust, SQLite) |
| `feresa-helper.exe` | `crates/helper` (Rust) |

The core talks to `claude` over its `stream-json` protocol (see [claude-wire.md](docs/notes/claude-wire.md)).

## Developing

Debug builds never call the real Claude Code. They talk to a fake `claude` that answers from a script, with no account, no network and no tokens:

```
cargo build -p feresa-agents --bin feresa-fake-claude
```

It answers `ok` to any message. `count to N slowly` streams a turn with a question, a command and a background agent.

- Set `FERESA_CLAUDE_EXE=real` to use Claude Code itself.
- Debug builds are named Feresa Dev and keep their data apart from the release build.
- `FERESA_DATA_DIR` and `FERESA_BACKUP_DIR` point the app at other folders.

Checks:

| Check | Command |
|---|---|
| Rust tests | `cargo test --workspace` |
| Lints and format | `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check` |
| Window tests | `npm test` in `apps\desktop` |
| Types | `npm run typecheck` in `apps\desktop` |
| Measured speed checks (headless browser) | `npm run measure` in `apps\desktop` |

GitHub Actions runs format, types, the window tests, clippy and the Rust tests on every pull request and every push to `main`.

The pictures on this page are of the real window with made-up work: `node docs/readme/pictures.mjs` takes them again.

<details>
<summary><strong>Repository layout</strong></summary>

```
apps/desktop/          the window: SolidJS interface (src), and Electron's main program (electron)
crates/core/           feresa-core: sessions, database, git, GitHub, MCP server
crates/agents/         drives agent CLIs (Claude Code), plus the fake claude for tests
crates/launcher/       feresa.exe as installed: opens the window, and stands in for it during an update
crates/shell/          what the window asks of Windows: updates, notifications, files, sign-ins, downloads
crates/shell-node/     the same as a native module for Electron
crates/helper/         feresa-helper: holds agent processes and terminals
crates/protocol/       the window <-> core protocol, exported to TypeScript
crates/helper-protocol/ the core <-> helper protocol
crates/link/           the link between paired computers
crates/phone/          the iPhone app's link and saved data
crates/phone-protocol/ the phone <-> core protocol
ios/                   the iPhone app: SwiftUI
scripts/               builds the iPhone app on a Mac
tools/                 install, update, end-to-end, icon and font scripts
docs/                  brief, decisions, progress and protocol notes
```

</details>

[brief.md](docs/brief.md) says what Feresa is and how it looks, [decisions.md](docs/decisions.md) records every design decision by topic, and [progress.md](docs/progress.md) covers building, updating and checking.

## The name

*Feresa attenuata* is the pygmy killer whale, a small cousin of the orca.

## License

Feresa is licensed under the [GNU General Public License v3.0](LICENSE). The bundled Geist and Geist Mono fonts are under the SIL Open Font License; their licence files are in `apps/desktop/src/styles/fitted`.

The browser blocks ads with the lists of [EasyList](https://easylist.to/) (GPL-3.0 or CC BY-SA 3.0) and [uBlock Origin](https://github.com/uBlockOrigin/uAssets) (GPL-3.0) and [uBlock Origin's scripts](https://github.com/gorhill/uBlock) (GPL-3.0), read by [adblock-rust](https://github.com/brave/adblock-rust) (MPL-2.0).
