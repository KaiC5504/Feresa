<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/logo-white.svg" />
    <img src="docs/readme/logo-black.svg" alt="Feresa's logo, a crescent moon ringed by a comet" width="104" />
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

- **Terminals** on this PC or an SSH host
- **Files** in a tree, with tabs to edit in
- **Rewind and fork** a chat from any earlier message
- **Apps in tabs**: Godot, an iOS simulator on a Mac, or another device's screen
- **Updates** that mostly go in while your agents work

## On your iPhone

<p align="center">
  <img src="docs/readme/iphone.webp" alt="Feresa on the iPhone" width="100%" />
</p>

See what your agents are doing, answer them, and start new sessions. The link to your computers is encrypted end to end. The app is early and not in the App Store: you [build it on a Mac](docs/progress.md#the-iphone-app).

## Your subscription, the official way

Feresa runs your own unmodified `claude` on your own sign-in. It never reads, stores or passes on your credentials, and it removes API keys from the agent's environment, so work runs on your subscription.

Feresa is not made by, affiliated with or endorsed by Anthropic.

## Install

There is no download yet, so you build it once. You need Windows 11, PowerShell 7, git, Node 24, Rust with the MSVC build tools, and Claude Code signed in. The GitHub pages also need `gh`, signed in.

```powershell
git clone https://github.com/KaiC5504/Feresa.git
cd Feresa\apps\desktop
npm install
cd ..\..
tools\update.ps1
tools\install.ps1 -To "$env:LOCALAPPDATA\Programs\Feresa"
```

Then open Feresa from Start. [More on installing and updating](docs/progress.md#getting-it-onto-another-computer).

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

## Developing

Debug builds use a fake `claude` by default, so testing costs no tokens. [progress.md](docs/progress.md) covers building and checks, [brief.md](docs/brief.md) the design.

## The name

*Feresa attenuata* is the pygmy killer whale, a small cousin of the orca.

## License

Feresa is licensed under the [GNU General Public License v3.0](LICENSE). The bundled Geist and Geist Mono fonts are under the SIL Open Font License; their licence files are in `apps/desktop/src/styles/fitted`.

The browser blocks ads with the lists of [EasyList](https://easylist.to/) (GPL-3.0 or CC BY-SA 3.0) and [uBlock Origin](https://github.com/uBlockOrigin/uAssets) (GPL-3.0) and [uBlock Origin's scripts](https://github.com/gorhill/uBlock) (GPL-3.0), read by [adblock-rust](https://github.com/brave/adblock-rust) (MPL-2.0).
