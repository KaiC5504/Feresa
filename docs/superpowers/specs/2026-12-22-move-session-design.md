# Move a session to another device: design

Issue #38, part 1 of 3. Working file: deleted in the change that builds it, once the decisions are in `docs/decisions.md`.

Items marked **(call)** were settled by Claude, not the owner.

## Why

A session's agent, chat, terminals and worktree live on the machine it was started on. When that machine is shut down, the work stops. The owner works on a Windows PC and a Windows laptop, and wants to say, in the chat, "I will be shutting down this PC, please move to the laptop", then shut the PC down while the work carries on there.

The owner's words:

- "Before I leave I will tell the claude session (specific session) that I will be shutting down this pc please move to _____ then it should do the job and then run there resume."
- "I do care which one it runs on. Please always ask me to specify which devices to run on."
- "No, dont have to keep copying."
- "All devices will be on the same WIFI."
- "do not use github. Try all local first, the worst will be using my VPS server never something in public."
- "Mac Mini is not here yet therefore mainly focus PC and laptop."

## The three parts

1. **Move** (this document): pair the PC and the laptop, move a session between them.
2. **Reach** (its own design): see and chat with another device's sessions in the sidebar, and a device picker on the New session page that starts on the current device.
3. **Mac mini** (its own design, once it is here): the core and helper on macOS. It is for long-running work, has little disk space, and shows nothing on its own screen, so it needs part 2.

Part 1 must not block 2 and 3: the link carries named requests, and nothing in the wire format is a Windows path the other side has to understand, except as text to show.

## Goals

- Asking in the chat moves that session, with all its chats, to the device the owner names.
- The first device can be shut down as soon as the chat says so.
- Nothing is lost or left running in two places, whatever fails and whenever.
- Nothing leaves the owner's own devices and network.

## Non-goals for part 1

- Continuous copies, or recovering a session from a device that is already off.
- Moving everything on a device at once.
- Chatting with a session on another device; the device picker for new sessions (part 2).
- The Mac (part 3), the iPhone (#8).
- Projects that are not git repositories; repositories with submodules, Git LFS or another repository nested inside; shallow or partial clones; a detached HEAD. The move refuses before anything stops and says why.
- Claude Code's own setup (CLAUDE.md in the home folder, skills, plugins, MCP servers, project memory). Each device has its own; a move never overwrites it.

## What must never happen

- A session able to run on two devices, unless the owner forces it after a warning ("If a device never comes back").
- A file, branch or folder of the owner's overwritten on the receiving device.
- The sign-in of Claude Code, Codex or GitHub read or sent (§3 of the decisions).
- Any contact with a public relay, discovery or lookup service.
- Feresa picking the device.

## Approaches

| | What | Trade-off |
|---|---|---|
| **1. Device to device over the planned link (picked)** | Each core talks to the other cores with iroh, the library planned for the iPhone link (§16) | One link for moves, part 2 and the phone. New library: the program grows by up to about 11 MB |
| 2. Device to device over our own encrypted home link | TLS over the Wi-Fi with what the core already has | Less new code now; a second link for the phone later |
| 3. The window connects to every device | No hop when chatting with another device | Moves still need devices to talk to each other, so two links |

Moving through GitHub is ruled out by the owner. The repository is public and chats can hold secrets.

## What was tried first

Throwaway tests on 2026-12-22, outside the repo:

- **iroh 1.7.0**, relay off, on loopback: connected in 6 ms, 300 MB in 2.1 s, and a device with an unknown key was turned away. Not tried: two real devices, discovery over Wi-Fi, the Windows Firewall prompt.
- **A moved conversation** (Claude Code 2.1.354, one real run of two Haiku messages): the `.jsonl` moved to another working folder's project folder, then `--resume <id>` there. It remembered what it had been told and knew its new folder.
- **Work in progress by git bundle**: an unpushed commit plus staged, unstaged, new and deleted files arrived in another clone with an identical `git status`. The source's own index and files were unchanged.

## What the owner sees

### Pairing, once per pair of devices

A **Devices** page lists this device's name and the paired devices, each on or off, with Rename and Unpair, and a **Pair a device** button. Pressing it on both devices within two minutes shows each the other's name. Picking it shows the same six digits on both screens, and the owner confirms on both.

Until Pair a device is first pressed, Feresa opens nothing on the network. From then on the link starts with the core. The first time, Windows asks whether Feresa may use the network; the page says to allow it for private networks, and that the Wi-Fi must be set to Private in Windows. When the other device does not show up, the page says to check those two things and offers an address field.

### Moving, by asking Claude

```
You:     I'm shutting down this PC, please move to the laptop
Claude:  A second chat is mid-answer and two background agents are running. Wait or stop them?
You:     stop them

         ┌ Moving to Laptop ────────────────────────────┐
         │ ✓ Laptop is ready                            │
         │ ✓ Chats closed                               │
         │ ● Sending the work            84 of 120 MB   │
         │ ○ Starting there                             │
         └──────────────────────────────────────────────┘

         Running on Laptop. You can shut this PC down.
```

- **No device named:** Claude asks, with the paired devices and which are on. This holds with only one other device paired too.
- **Something else is running** (another chat's turn, background agents or commands, a program in a terminal, another session's turn in the same folder): Claude lists it and asks: wait, or stop. Waiting covers turns and background work, with no time limit. A program in a terminal, or a chat with an unanswered question, never ends by itself, so those are listed as needing stop. If a question comes up during a wait, the owner gets the usual alert. Another session's turn is only ever waited for, never stopped.
- **The project is not on the other device:** Claude says how big it is and where it would go, and asks. It is sent from this device, not cloned from GitHub.
- **It fails:** the card says why in plain words, the session is unlocked, and it stays here. Feresa also sends its usual alert, as the owner may have walked off.

**Move to…** in a session's right-click menu does the same with no message to Claude, for when the plan's limit is used up **(call)**. It asks the same questions in a dialog.

### Afterwards

- **On the laptop:** the session is in the sidebar under its project, unread, with its chats, images, links and terminals (their history, with fresh shells). A line in the chat says where it came from. Claude carries on with what was left. Feresa does not switch to it (§8 of the decisions).
- **On the PC:** the session stays, marked "Moved to Laptop". Its chats can be read, and the message box is replaced by that line, with "Use here again" beside it (see "If a device never comes back"). Nothing in it can start an agent or a terminal. Its files stay until the owner deletes the session. If they are unchanged since the move, deleting it raises no warning about uncommitted or unmerged work. Its issue drafts go along and leave the PC's list, so none can be posted twice.
- **Moving it back** works the same way and makes the PC's session live again.

The look of the Devices page, the card and the moved state is the owner's to pick from samples in `docs/ui/devices-round-1.html` before that part is built. The core work does not wait for it.

## How it works

### The link

- New crate `crates/link`: iroh with default features off (no port mapping), `presets::Minimal`, `RelayMode::Disabled`, and `iroh-mdns-address-lookup` for finding devices on the network. Never `presets::N0`. A test asserts that the endpoint has no relay and no lookup other than the local one, and a check while idle and connected confirms no traffic leaves the local network.
- The core owns it, so it works with the window closed. Each device's key is a file in the data folder, made at the first pairing, never in the database or its backups.
- Only paired keys are accepted, checked before anything is read, except for the pairing exchange itself, and that only while Pair a device is open.
- **Pairing digits:** both sides commit to a random number before either reveals it, and the digits come from both keys and both numbers, so a device in the middle cannot make them match. One try per press of the button.
- Paired devices are kept in the database: key, name, last known addresses, when last seen. The last addresses are tried alongside discovery.
- The link has its own version number, exchanged first. When it differs, the refusal names the device that needs updating. Everything sent is JSON records plus raw byte streams, not database rows, so the two databases may be at different versions.
- **If the Wi-Fi keeps devices apart** (some routers do), the fallback is the owner's own relay on their VPS, encrypted end to end, set by its address. It is built only if the check on the two real devices shows it is needed **(call)**.

### Asking for a move

One new tool on Feresa's MCP server, `move_session`:

- `device` (optional): without it, or with a name that matches none, the answer lists the paired devices and tells Claude to ask the owner.
- `running` (optional, `wait` or `stop`): needed when something else in the session runs; without it the answer lists what does.
- `project_folder` (optional): needed when the project is not there; without it the answer gives the size and a suggested folder.
- `continue_with` (optional): what Claude should go on with once there.

The description says: only when the owner asks, and never choose the device. Like `post_issue`, it goes through the chat's permission mode.

The tool runs inside a turn, which the move would cut off. So once everything is settled it answers "The move starts when this turn ends. End your turn now." and the core starts the move at the end of the turn. With `wait`, it starts once the whole session is quiet. A message the owner sends before then cancels a waiting move, and the card says so **(call)**.

### The move

The core on the sending device drives it. Each step is saved, so a restart on either side picks up or undoes it.

1. **Check, with nothing stopped.** The other device answers whether it: is on and on the same link version; has Claude Code, signed in (`claude auth status`, reading only `loggedIn` and `projectsDirectory`), no older than this device's; has the project; and has room on the disk. This side checks that it is a git repository without submodules or LFS, and not in the middle of a merge, rebase or cherry-pick.
2. **Freeze.** The session refuses sends. Agents and shells end, chats are saved. If one does not end in time, the move fails: it could still be writing. A turn cut off by `stop` is noted, so it carries on there, and messages still waiting behind it are sent again there after it.
3. **Pack and send** into a staging folder on the other device, with a SHA-256 for each part:
   - **Work:** two commits made from a copy of the index (what is staged, then everything not ignored), kept under `refs/feresa/move/<session>`. A git bundle holds these and the branch, without the commits the other device said it has. The owner's branch, index and files are not touched.
   - **Ignored files** such as `.env`: single ignored files up to 5 MB each and 50 MB in all. Wholly ignored folders (`node_modules`, `target`) and links are left out. Signing keys and certificates (`.p8`, `.p12`, `.pfx`, `.jks`, `.keystore`, `.pem`, `.key`) are never sent. Files left out for their size or kind are named in the chat. **(call)**
   - **Conversations:** each chat's `<id>.jsonl` and its `<id>` folder.
   - **Feresa's own:** the session, chats, items, images, terminal histories, issue drafts and each chat's Remote Control choice, with their ids kept. An id already used there by something else stops the move.
4. **Install there**, with the session locked: the project if needed, the branch, a worktree, the staged and unstaged state as it was, the ignored files, and the conversations (in the project folder Claude Code uses for the new path). It then starts Claude for each chat that has a conversation, to prove it resumes, and ends it again. A conversation that cannot be found fails at once, before any message. This start sends no message, leaves out `CLAUDE_CODE_RESUME_INTERRUPTED_TURN` and keeps Remote Control off, so nothing can make it work. The records stay in the staging folder until step 6.
5. **Hand over.** Only when the other device says it is ready does this device record "moved", in one database write, and back up its database at once, so a restored backup cannot bring the session back to life. Then it tells the other to go. If the backup fails, the card says so and the move still completes.
6. **Go.** The other device puts the records in its database, backs it up, and sends Claude the continuing message: that it moved, the old and new folder, what was stopped, and `continue_with`. Cut-off turns carry on by themselves. With nothing to go on with, no message is sent; the note goes along with the owner's next one. This side then shows "You can shut this PC down".

**Who owns the session** is decided by one thing: the "moved" write in step 5. Before it, the sending device owns the session; after it, the receiving one does. The receiver never runs a session without a go for that very attempt, and each attempt has its own id, so a late reply from a cancelled one does nothing.

**If something fails**

| When | What happens |
|---|---|
| Before "moved" is written, on either side, or a restart then | The sender unlocks the session and keeps it. The receiver undoes its install, now or when it next hears from the sender. |
| After it, before the receiver has answered the go | The sender repeats the go until it is answered, also after a restart. The card says to leave this device on. |
| The sender is off in that gap | The receiver shows the session as arriving and locked. It asks the sender whenever it is reachable, and gets go or cancelled. |

Start-up recovery, which resumes cut-off turns, skips every session that is moving, moved or arriving.

**Undo puts the receiver back as it was.** Before changing anything the owner already had there (a branch to fast-forward, an old worktree, an ignored file, an older conversation file), the install saves it aside, and the undo restores it. A branch the owner has moved in the meantime is left alone. What was set aside is deleted after the go.

**If a device never comes back** (lost, wiped, or off when it should not be), the owner can press "Use here again" on a moved session, or "Carry on here" on an arriving one. It warns that the other device may also have it, with newer work. Each session carries a number that goes up with every move and every such press. When the two devices next meet, the higher number keeps the session and the other copy locks, with its files left alone. **(call)** Unpairing is refused during a move and changes nothing about sessions already moved.

### Where the work lands

- **Matching the project:** the same GitHub repository, or else the same first commit. With several matches, the same path wins, then Claude asks.
- **A project not there** is sent whole as a bundle: all branches, tags and what is known of `origin`, without stashes. It is set up with the same `origin` address and default branch, and added to Feresa there. The suggested folder is the same path when that drive exists, otherwise `<home>\Feresa\<name>`.
- **A first arrival always gets a worktree**, in the usual `.feresa-worktrees` place, so the receiving device's project folder is never touched **(call)**. A session that worked in the project folder itself arrives on a new branch named after its branch and device, such as `main-from-pc`, and the chat says so. Everything uncommitted in that folder goes along, and Claude says so first when other sessions share the folder.
- **A worktree session's branch** keeps its name when it is free there, or can be fast-forwarded and is not checked out. Otherwise it gets `-2` and on.
- **Moving back** uses the old place again, worktree or project folder, on its old branch, if nothing in it changed since the move (its saved work commit still matches) and no other session is working in it. Otherwise the session arrives in a new worktree and the old place is left alone.

## Code this touches

- `crates/link` (new): endpoint, pairing, discovery, framed requests and byte streams, behind a trait so the core's tests run two cores in one process with no network.
- `crates/core`: `moves` (new: the steps above, packing, installing), devices and moves in the store with a schema migration, a locked state for sessions that `threads`, `terminals`, `worktrees` and the handlers respect, the MCP tool, and start-up recovery.
- `crates/protocol`: device and move methods and events, and where a session is (here, moving, moved to a device, arriving).
- `apps/desktop`: the Devices page, the card, the moved state, the menu entry and its dialog, and the fake connection.
- `docs`: decisions §3 (the tool and the continuing message are new things Claude is sent), §16 (no public rendezvous service; local first, the owner's VPS last), and a new section for moves; the brief; `progress.md` for pairing and the firewall.

The helper does not change (a busy terminal is one whose shell, known by its process id, has a running child), so the update goes in without stopping anything. Both devices need this build.

## Checks

- **Two cores in one process**, with real git repositories and the fake `claude`: every state of work in progress; project present, missing, and with a busy branch; another chat running, with `wait` and with `stop`; moving there and back.
- **Failure at every step**, on each side, lost replies, restarts and a database restored from a backup included: the session can run on exactly one device, and the receiver is as it was before.
- **Pairing:** a stranger is refused, wrong digits pair nothing, unpairing cuts off at once.
- **Speed:** the measured checks still pass, and a core that never paired opens no socket and uses no more idle CPU.
- **The real thing, with the owner:** the PC and the laptop on the home Wi-Fi: pairing, the firewall prompt, a move of a scratch project with real Claude Code, then shutting the PC down. This decides whether the VPS relay is needed.

## Left to the builder

Names of methods, tables and states; message wording within the owner's style; frame format; how progress is reported; retry timings.
