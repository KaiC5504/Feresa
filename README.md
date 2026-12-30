# Feresa

<img src="docs/icon/feresa-logo.svg" alt="Feresa's logo, a crescent moon ringed by a comet" width="96" align="right">

Feresa is a Windows desktop app for working with AI coding agents. It runs the Claude Code CLI you already have installed and signed in, and puts chats, sessions, worktrees, terminals, changes and GitHub in one window.

It is a personal project, built for its author's own use first, and it is still early. It runs only on Windows, and Claude Code is the only agent it supports for now. Codex support is planned.

Feresa is named after the pygmy killer whale, a small cousin of the orca.

## What it does

- **Claude chat** streams answers, tool calls, plans, questions and permission prompts, along with background agents and context usage.
- **Sessions and worktrees.** Each session can work in its own git worktree and branch, and the sidebar shows every session's status and branch.
- **Terminals** sit in tabs beside the chat and keep their shells when Feresa updates.
- **Changes**: see what a session changed, as diffs.
- **GitHub**, through your installed `gh`:
  - browse issues and pull requests
  - start sessions from them, several at once if you like
  - see a session's pull request
  - let Claude draft issues from the chat or the New issue page
- **Issues without GitHub**: a project with no GitHub remote keeps its issues in Feresa, on your PC.
- **Browser tabs** open web pages beside the chat, and Claude can work in them while you watch.
- **Moving a session** to another of your paired computers on the same network, where it carries on.
- **An iPhone app**, at an early stage: see what your agents are doing, answer their questions and permission prompts, chat, and use a session's terminals and web pages.
- **Updates that keep your work running.** Agents and terminals live in a small helper process, so most updates swap in without stopping a running turn.

## How it works

Feresa is three programs that sit side by side:

| Program | Built from | Does |
|---|---|---|
| `feresa.exe` | `apps/desktop` (Electron, SolidJS), `crates/launcher` | The window |
| `feresa-core.exe` | `crates/core` (Rust) | Sessions, the SQLite database, git, GitHub through `gh`, the agent connection |
| `feresa-helper.exe` | `crates/helper` (Rust) | Holds every `claude` process and terminal shell, so a core update does not stop them |

The core talks to `claude` over its `stream-json` protocol (see `docs/notes/claude-wire.md`).

### Your subscription, the official way

Feresa runs your own unmodified `claude` binary as a child process. You sign in through Claude Code's own login, and Feresa never reads, stores or passes on your credentials. It removes API-key variables from the agent's environment, so turns run on your Claude subscription rather than API billing.

Feresa is not made by, affiliated with or endorsed by Anthropic.

## Building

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

`tools\update.ps1` builds everything and puts the window's files into `%LOCALAPPDATA%\Feresa\window`; `tools\install.ps1` copies the three programs to `D:\Apps\Dev\Feresa` (or `-To <folder>`) and adds Feresa to the Start menu. After that, the running app picks up every build that `tools\update.ps1` stages. `docs/progress.md` covers updating in full.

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

## Repository layout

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

- `docs/brief.md` says what Feresa is and how it looks.
- `docs/decisions.md` records every design decision by topic.
- `docs/progress.md` covers building, updating and checking.

## License

Feresa is licensed under the [GNU General Public License v3.0](LICENSE). The bundled Geist and Geist Mono fonts are under the SIL Open Font License; their licence files are in `apps/desktop/src/styles/fitted`.

The browser blocks ads with the lists of [EasyList](https://easylist.to/) (GPL-3.0 or CC BY-SA 3.0) and [uBlock Origin](https://github.com/uBlockOrigin/uAssets) (GPL-3.0) and [uBlock Origin's scripts](https://github.com/gorhill/uBlock) (GPL-3.0), read by [adblock-rust](https://github.com/brave/adblock-rust) (MPL-2.0).
