# Move a Session to Another Device: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The owner pairs the PC and the laptop, tells Claude "move to the laptop", and the session carries on there while the PC can be shut down.

**Architecture:** Each core gets a device link (new crate `crates/link`, iroh with every public service off) and a `moves` module. The sending core drives a saved state machine: check, freeze, pack and send, install, hand over, go. One database write on the sender decides who owns the session.

**Tech Stack:** Rust (tokio, rusqlite, iroh 1.7, iroh-mdns-address-lookup 0.6.1), git bundles, SolidJS window.

**Spec:** `docs/superpowers/specs/2026-12-22-move-session-design.md`. Read it before any task.

## Global Constraints

- Follow `CLAUDE.md`: never touch the owner's running Feresa or `%LOCALAPPDATA%\Feresa`; stop only pids you started; the fake `claude` in every test; subagents on Opus only.
- Code comments: only a why the code cannot show. No names, dates, history or "not built yet".
- Never `presets::N0`, `N0DisableRelay`, a pkarr or DNS lookup, or a relay. iroh with `default-features = false, features = ["tls-ring"]`.
- No test may bind anything but `127.0.0.1`: a wider bind raises a Windows Firewall prompt on the owner's screen. mDNS is never started in a test.
- Nothing listens on the network until the first Pair a device.
- Never read, send or log a login. From `claude auth status --json` read only `loggedIn` and `projectsDirectory`.
- Limits: ignored files 5 MB each, 50 MB in all; pairing window 2 minutes; code of 6 digits.
- Never sent: `.p8 .p12 .pfx .jks .keystore .pem .key` (any case), wholly ignored folders, links.
- Start child programs with `feresa_agents::spawn_alone` (`crates/core/clippy.toml` enforces it).
- Messages the owner reads: plain words, no "Feresa error" codes, as in `threads/notices.rs`.
- Every task ends with `cargo fmt --check`, `cargo clippy -p <crate> --all-targets -- -D warnings` and its own tests passing. Run the crate's tests, not the workspace's; Task 13 runs everything.

## Review Focus

1. The other device sleeps or loses Wi-Fi mid-send: the move fails within 30 s without progress, the session unlocks here, and the other side undoes its part. (Task 9)
2. A chat with no conversation yet, or one Claude Code has deleted: it moves with Feresa's copy and starts fresh, and does not fail the move. (Task 7)
3. File names with spaces, non-ASCII letters or paths over 260 characters arrive unchanged. (Task 6)
4. The two devices have different `core.autocrlf`: files arrive with the same bytes and `git status` lists the same files. (Task 6)
5. Two chats of one session ask to move at once, or Move is pressed twice: one move runs, the second answers `conflict`. (Task 9)

## Order

Task 1 first. Then three lines side by side, each in its own worktree: **link** (2, 3), **sessions** (4, 5), **packing** (6, 7). Task 12's samples can start at once. Then 8 to 11 in order, 12 (after the owner's pick), 13.

## Files

| File | Holds |
|---|---|
| `crates/protocol/src/device.rs` | Devices, pairing, moves, a session's place |
| `crates/link/src/{lib,frame,memory,net,pairing}.rs` | The `Link` trait, framing, the in-process network for tests, iroh, the digits |
| `crates/core/src/store/{devices,moves}.rs` | Rows |
| `crates/core/src/devices.rs` | The link's life, pairing, presence, answering peers |
| `crates/core/src/moves/{mod,check,wire}.rs` | Types shared by both sides, what a move needs, messages |
| `crates/core/src/moves/{send,receive}.rs` | The two halves of the state machine |
| `crates/core/src/moves/{work,ignored,conversations,records}.rs` | One kind of cargo each: pack, install, undo |
| `crates/core/src/claude_home.rs` | Where Claude Code keeps conversations, and whether it is signed in |
| `crates/core/src/handlers/{devices,moves}.rs` | Window methods |

---

### Task 1: Protocol

**Files:** Create `crates/protocol/src/device.rs`. Modify `lib.rs` (`PROTOCOL_VERSION` 5), `model.rs`, `rpc.rs`, `tests/golden.rs`, the bindings (`cargo run -p feresa-protocol --bin export-bindings`), `apps/desktop/src/client/fake.ts`.

**Produces:**

```rust
pub struct DeviceId(pub String);            // the public key, hex
pub struct MoveId(pub String);              // new for every attempt
pub struct Device { pub id: DeviceId, pub name: String, pub online: bool, pub last_seen_ms: Option<i64> }
pub struct FoundDevice { pub id: DeviceId, pub name: String }
pub struct PairConfirm { pub device: FoundDevice, pub digits: String, pub confirmed_here: bool }
pub struct Pairing { pub until_ms: i64, pub found: Vec<FoundDevice>, pub confirm: Option<PairConfirm>, pub failed: Option<String> }
pub struct Devices { pub name: String, pub linked: bool, pub addresses: Vec<String>, pub devices: Vec<Device>, pub pairing: Option<Pairing> }

#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionPlace { Here, Moving { device: String }, Moved { device_id: DeviceId, device: String }, Arriving { device_id: DeviceId, device: String } }
// Session gains `place`, default Here and left out of the JSON when Here

pub enum MoveRunning { Wait, Stop }
pub enum RunningKind { Chat, Question, BackgroundAgent, BackgroundCommand, Terminal, OtherSession }
pub struct RunningThing { pub kind: RunningKind, pub name: String, pub can_wait: bool, pub can_stop: bool }
pub struct MissingProject { pub bytes: u64, pub folder: String }
pub struct MoveCheck { pub problem: Option<String>, pub running: Vec<RunningThing>, pub missing_project: Option<MissingProject>, pub shares_folder: Vec<String> }

#[serde(tag = "type", rename_all = "snake_case")]
pub enum MovePhase { Waiting, Closing, Sending { sent: u64, total: u64 }, Starting, HandingOver, Done, Failed { why: String }, Cancelled }
pub struct Move { pub id: MoveId, pub session_id: SessionId, pub thread_id: Option<ThreadId>, pub device_id: DeviceId, pub device: String, pub phase: MovePhase, pub left_out: Vec<String> }
```

| Method | Params | Result |
|---|---|---|
| `device.list` | `Empty` | `Devices` |
| `device.pair_start`, `device.pair_stop` | `Empty` | `Devices` |
| `device.pair_pick` | `{ device_id }` | `Empty` |
| `device.pair_address` | `{ address }` | `Empty` |
| `device.pair_confirm` | `{ same: bool }` | `Empty` |
| `device.rename` | `{ device_id?, name }` (none: this device) | `Empty` |
| `device.unpair` | `{ device_id }` | `Empty` |
| `session.move_check` | `{ session_id, device_id, thread_id? }` | `MoveCheck` |
| `session.move` | `{ session_id, device_id, thread_id?, running?, project_folder?, continue_with? }` | `Move` |
| `session.move_cancel` | `{ session_id }` | `Empty` |
| `session.take` | `{ session_id }` | `Session` |
| `move.list` | `Empty` | `Vec<Move>` |

Events: `devices.changed: Devices`, `move.changed: Move`.

- [ ] **Step 1:** Golden tests in `tests/golden.rs`, one each for `session.move`, `session.move_check`, `devices.changed`, `move.changed` and a session with `place` `moved`; and `a_session_without_place_reads_as_here`: the existing `session_with_links.json` still parses and `place == SessionPlace::Here`.
- [ ] **Step 2:** `cargo test -p feresa-protocol`. Expected: FAIL to compile.
- [ ] **Step 3:** Add the types and table rows. Store `place` nowhere yet: `store/sessions.rs` fills `SessionPlace::Here`.
- [ ] **Step 4:** Export the bindings. In `fake.ts` add the methods over in-memory state: one paired device `Laptop` online, one `Mac mini` offline; `session.move` steps through the phases on timers and ends `Done` with the session `moved`.
- [ ] **Step 5:** `cargo test -p feresa-protocol`, `cargo check --workspace`, and in `apps/desktop` `npm run typecheck`. Expected: PASS. Commit `Protocol for devices and moves`.

### Task 2: The link's interface, frames and test network

**Files:** Create `crates/link/{Cargo.toml,src/lib.rs,src/frame.rs,src/memory.rs}`. Test `crates/link/tests/link.rs`.

**Produces:**

```rust
pub const LINK_VERSION: u32 = 1;
pub struct PeerId(pub [u8; 32]);                       // Display and FromStr as hex
pub struct Stream { pub send: Box<dyn AsyncWrite + Send + Unpin>, pub recv: Box<dyn AsyncRead + Send + Unpin> }
pub enum Incoming { Stream { from: PeerId, stream: Stream }, Pairing { from: PeerId, stream: Stream } }
pub enum LinkEvent { Incoming(Incoming), Found { id: PeerId, name: String }, Lost(PeerId), Online(PeerId), Offline(PeerId) }

pub trait Link: Send + Sync {
    fn id(&self) -> PeerId;
    fn addresses(&self) -> Vec<SocketAddr>;
    fn set_paired(&self, peers: Vec<(PeerId, Vec<SocketAddr>)>);   // dropping one closes its connection
    fn set_pairing(&self, open: bool);                             // announce by name and accept strangers for pairing only
    fn open(&self, to: PeerId) -> BoxFuture<'static, io::Result<Stream>>;
    fn open_pairing(&self, to: PeerTarget) -> BoxFuture<'static, io::Result<(PeerId, Stream)>>;
    fn close(&self) -> BoxFuture<'static, ()>;
}
pub enum PeerTarget { Id(PeerId), Address(SocketAddr) }
pub trait Links: Send + Sync {                                     // makes this device's link when it is first needed
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<(Arc<dyn Link>, mpsc::Receiver<LinkEvent>)>>;
}
pub mod frame { pub async fn write<T: Serialize>(..., &T) -> io::Result<()>; pub async fn read<T: DeserializeOwned>(...) -> io::Result<T>; }  // u32 length, JSON, at most 32 MB
pub mod memory { pub struct Network; impl Network { pub fn new() -> Arc<Self>; pub fn cut(&self, a: PeerId, b: PeerId); pub fn heal(&self, ...); pub fn drop_replies(&self, from: PeerId, n: usize); } /* impl Links */ }
```

- [ ] **Step 1:** Tests on `memory`: `a_paired_device_gets_its_stream`, `a_stranger_gets_an_error_and_no_stream`, `a_stranger_can_pair_only_while_pairing_is_open`, `unpairing_closes_open_streams`, `a_cut_network_fails_reads_within_a_second`, `a_frame_over_32_mb_is_refused_before_it_is_read`.
- [ ] **Step 2:** `cargo test -p feresa-link`. Expected: FAIL.
- [ ] **Step 3:** Implement over `tokio::io::duplex`.
- [ ] **Step 4:** Run again. Expected: PASS. Commit `The device link's interface and a test network`.

### Task 3: iroh and pairing digits

**Files:** Create `crates/link/src/{net,pairing}.rs`. Tests `crates/link/tests/{net,pairing}.rs`.

**Consumes:** Task 2. **Produces:**

```rust
pub struct IrohLinks { pub bind: Bind }              // impl Links
pub enum Bind { Lan, Loopback }                      // Loopback: 127.0.0.1 and no mDNS, for tests
pub enum Side { Asks, Answers }
pub async fn exchange(stream: &mut Stream, side: Side, mine: PeerId, theirs: PeerId, name: &str) -> io::Result<Agreed>;
pub struct Agreed { pub digits: String, pub name: String }
pub async fn confirm(stream: &mut Stream, same: bool) -> io::Result<bool>;   // true only when both said the same
```

Digits: the asker sends `SHA256("feresa pair v1" || Na)`, the answerer sends `Nb`, the asker reveals `Na`, the answerer checks it. Digits are the first 4 bytes, big endian, of `SHA256("feresa digits v1" || asker id || answerer id || Na || Nb)` modulo 1,000,000, zero-padded to 6. Nonces are 32 random bytes.

Two ALPNs: `feresa/link/1` for paired keys, `feresa/pair/1`. A connection on the first from an unpaired key is closed before a stream is accepted. Keep-alive every 5 s, idle timeout 15 s; those drive `Online` and `Offline`. With `Bind::Lan`, use mDNS with the user data `feresa:<name>`, and offer in `Found` only peers with that prefix.

- [ ] **Step 1:** `pairing.rs`: `both_sides_see_the_same_digits`; `a_changed_reveal_is_refused`; `a_key_swapped_in_the_middle_gives_different_digits` (relay the exchange between two sides that each see the relay's id); `one_no_pairs_nothing`; `digits_keep_leading_zeros`.
- [ ] **Step 2:** `net.rs` on `Bind::Loopback`: the six tests of Task 2 that apply to a real link, plus `no_public_service_is_configured` (no relay in `addr()`, `home_relay_status()` empty) and `ten_megabytes_arrive_whole` by SHA-256.
- [ ] **Step 3:** Run, see them fail, implement `Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)`, run again. Expected: PASS.
- [ ] **Step 4:** `cargo tree -p feresa-link -e features` shows no `portmapper`. Commit `Devices link over iroh and pair by digits`.

### Task 4: Devices, moves and a session's place in the database

**Files:** Modify `store/migrations.rs` (schema 10), `store/mod.rs`, `store/sessions.rs`. Create `store/devices.rs`, `store/moves.rs`. Tests in those modules.

Migration 10: `devices (id PRIMARY KEY, name, addresses_json, last_seen_ms, paired_ms)`; `moves (id PRIMARY KEY, session_id, outgoing INTEGER, device_id, state TEXT, json TEXT, created_ms, updated_ms)` with no foreign key on the session, since an arriving one has no row yet; `sessions` gains `place_json TEXT` and `epoch INTEGER NOT NULL DEFAULT 0`.

**Produces:**

```rust
// store::sessions
pub fn place(db, id: &SessionId) -> anyhow::Result<Option<(SessionPlace, u64)>>;      // with its epoch
pub fn set_place(db, id: &SessionId, place: &SessionPlace, epoch: u64) -> anyhow::Result<Option<Session>>;
pub fn runs_here(db, id: &SessionId) -> anyhow::Result<bool>;                          // place is Here
// store::devices: list, get, upsert, rename, remove, seen(id, addresses, at_ms)
// store::moves
pub enum MoveState { Waiting, Closing, Sending, Installing, Moved, Done, Cancelled, /* incoming */ Receiving, Ready, Live, Undone }
pub struct MoveRow { pub id: MoveId, pub session_id: SessionId, pub outgoing: bool, pub device_id: DeviceId, pub state: MoveState, pub plan: serde_json::Value }
pub fn save(db, row: &MoveRow); pub fn get(db, id: &MoveId); pub fn unfinished(db) -> Vec<MoveRow>;
pub fn hand_over(db: &mut Connection, id: &MoveId) -> anyhow::Result<Session>;         // one transaction: move Moved, session Moved, epoch + 1, its drafts gone from draft.list
```

- [ ] **Step 1:** Tests: `schema_9_moves_up_with_every_session_here`; `hand_over_is_all_or_nothing` (a failing statement leaves both rows as they were); `threads::under_way_skips_sessions_not_here`; `a_moved_sessions_drafts_are_not_listed`.
- [ ] **Step 2:** Run `cargo test -p feresa-core --lib store`, fail, implement, pass. Commit `Devices, moves and where a session is, in the database`.

### Task 5: A session that is not here runs nothing

**Files:** Modify `threads/{mod,runtime}.rs`, `terminals/mod.rs`, `handlers/{sessions,terminals,threads,thread_live,changes,github}.rs`, `worktrees.rs`, `live.rs`. Test `crates/core/tests/locked.rs`.

**Produces:**

```rust
impl Core { pub(crate) async fn session_here(&self, id: &SessionId) -> Result<Session, RpcError>; }   // `conflict` with "This session is moving to Laptop." / "This session runs on Laptop now."
impl Threads {
    pub(crate) async fn freeze(&self, core: &Arc<Core>, id: &SessionId) -> Result<Vec<Frozen>, StillRunning>;  // saves, ends every agent, waits for each exit
    pub(crate) async fn running(&self, core: &Arc<Core>, id: &SessionId, except: Option<&ThreadId>) -> Vec<RunningThing>;
}
pub(crate) struct Frozen { pub thread_id: ThreadId, pub cut_off: bool }
impl Terminals { pub(crate) fn busy(&self, id: &SessionId) -> Vec<Terminal>; pub(crate) async fn end_session(&self, core: &Arc<Core>, id: &SessionId) -> Result<(), RpcError>; }  // ends shells, keeps rows and logs
pub async fn worktrees::saved_as(folder: &Path, work: &str) -> anyhow::Result<bool>;   // Task 6's `Work::work` still matches the folder
```

Allowed while not here: list, open, items, rename, pin, archive, mark read, delete, image, changes list and diff. Everything that starts, sends, writes or creates a pull request answers `conflict`. `ThreadTask` checks the place when it loads and before `start_agent`. A shell is busy when a process has its pid as parent (Toolhelp snapshot).

`delete` of a `Moved` session whose folder still matches its saved work skips `ensure_nothing_lost`.

- [ ] **Step 1:** Tests with the fake `claude`: `a_moved_session_refuses_every_method_that_works` (loop over the list above); `its_chats_still_open_and_page`; `a_core_restart_resumes_no_turn_of_a_moving_moved_or_arriving_session`; `freeze_saves_a_cut_off_turn_and_ends_the_agent`; `freeze_reports_an_agent_that_does_not_exit`; `queued_messages_stay_queued_through_a_freeze`; `a_shell_running_ping_is_busy_and_an_idle_one_is_not`; `deleting_a_moved_session_unchanged_since_asks_nothing`, and `…changed_since_still_refuses`.
- [ ] **Step 2:** Run `cargo test -p feresa-core --test locked`, fail, implement, pass. Also `--test threads --test terminals --test order`. Commit `A session that is not here runs nothing`.

### Task 6: Carrying the work in git

**Files:** Create `moves/work.rs` (and `moves/mod.rs` with the module list). Modify `git.rs` (a time limit per call, stdin, extra env). Tests in `crates/core/tests/carry_work.rs`; make `moves` public to tests with `#[doc(hidden)] pub`.

**Produces:**

```rust
pub struct Work { pub branch: String, pub head: String, pub staged: String, pub work: String, pub base: Option<String> }
pub async fn refuse_reason(folder: &Path) -> anyhow::Result<Option<String>>;
pub async fn tips(repo: &Path) -> anyhow::Result<Vec<String>>;                         // what the receiver has
pub async fn pack(folder: &Path, session: &SessionId, known: &[String], whole: bool, out: &Path) -> anyhow::Result<Work>;
pub struct Landing { pub repo: PathBuf, pub place: LandingPlace }
pub enum LandingPlace { New { branch: String }, Back { folder: PathBuf, last: Work } }
pub struct Landed { pub folder: PathBuf, pub branch: String, pub made_branch: bool, pub undo: WorkUndo }  // WorkUndo: Serialize + Deserialize
pub async fn install(bundle: &Path, work: &Work, to: Landing) -> anyhow::Result<Landed>;
pub async fn undo(undo: &WorkUndo) -> anyhow::Result<()>;
pub async fn set_up_project(bundle: &Path, folder: &Path, origin: Option<&str>, origin_head: Option<&str>) -> anyhow::Result<()>;
```

The packing, tried and working:

```
cp <git-path index> <tmp>; staged=$(git write-tree)
work=$(GIT_INDEX_FILE=<tmp> git add -A && git write-tree)
S=$(git commit-tree $staged -p HEAD); W=$(git commit-tree $work -p $S)
git update-ref refs/feresa/move/<session> $W
git bundle create <out> refs/feresa/move/<session> refs/heads/<branch> [--branches --tags --remotes=origin] ^<known>…
# install, in the new worktree on <branch>:
git read-tree -m -u HEAD $W; git read-tree $S
```

`known` is first cut to commits this repository has. Commits are made with a fixed `Feresa <feresa@localhost>` author, so a missing git identity does not matter. Pass `-c core.autocrlf=false -c core.safecrlf=false -c core.longpaths=true` to `add`, `read-tree` and `worktree add` so bytes stay as they are. The branch rules are the spec's "Where the work lands"; `refuse_reason` covers submodules, LFS (`filter=lfs` in any `.gitattributes`), nested repositories, shallow and partial clones, a detached HEAD, and an unfinished merge, rebase, cherry-pick, revert or bisect.

- [ ] **Step 1:** Tests over real repositories in temp folders: `every_state_arrives_as_it_was` (unpushed commit, staged, staged then changed, deleted, renamed, new, binary, executable bit; `git status --porcelain=v1 -z` and every file's bytes equal); `the_source_is_untouched` (index bytes, HEAD, files); `odd_names_and_long_paths_arrive`; `different_autocrlf_keeps_the_bytes`; `a_missing_project_is_set_up_whole` (branches, tags, `origin` address, `origin/HEAD`, no stash); `a_taken_or_diverged_branch_gets_a_number`; `a_branch_behind_is_fast_forwarded`; `a_folder_session_lands_on_main_from_pc`; `moving_back_reuses_an_unchanged_place`; `…a_changed_place_is_left_alone`; `undo_restores_a_fast_forwarded_branch_and_an_old_worktree`; `undo_leaves_a_branch_the_owner_moved`; one test per refusal, checking its sentence names the cause.
- [ ] **Step 2:** Run `cargo test -p feresa-core --test carry_work`, fail, implement, pass. Commit `Pack a session's work in git and land it elsewhere`.

### Task 7: Carrying ignored files, conversations and records

**Files:** Create `moves/{ignored,conversations,records}.rs`, `claude_home.rs`. Modify `lib.rs` (`CoreConfig::claude_home: Arc<dyn ClaudeHome>`), `main.rs`, `crates/agents/src/bin/feresa-fake-claude.rs`. Test `crates/core/tests/carry_rest.rs`.

**Produces:**

```rust
pub trait ClaudeHome: Send + Sync { fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>>; }
pub struct HomeStatus { pub signed_in: bool, pub projects_dir: PathBuf, pub version: String }

// ignored
pub struct Picked { pub files: Vec<PathBuf>, pub left_out: Vec<String> }            // relative paths
pub async fn pick(folder: &Path) -> anyhow::Result<Picked>;
// conversations
pub fn find(projects_dir: &Path, id: &str) -> Option<ConversationFiles>;           // <any project>/<id>.jsonl and <id>/
pub fn folder_name(cwd: &Path) -> String;                                          // non-alphanumerics to '-', cut to 200
// both: pack into a folder, install(from, to) -> Undo, undo
// records
pub struct Records { pub session: Session, pub branch_reused: bool, pub threads: Vec<ThreadRecord>, pub terminals: Vec<TerminalRecord>, pub drafts: Vec<IssueDraft> }
pub struct ThreadRecord { pub thread: Thread, pub seq: u64, pub meta: ThreadMeta, pub items: Vec<Item>, pub remote: Option<bool>, pub cut_off: bool }
pub fn read(db, id: &SessionId) -> anyhow::Result<Records>;
pub fn clash(db, records: &Records) -> anyhow::Result<Option<String>>;             // an id used by another session
pub fn write(db: &mut Connection, records: &Records, at: &Landed, project: &ProjectId, epoch: u64) -> anyhow::Result<Session>;  // replaces this session's older copy
```

`pick` reads `git ls-files -oi --exclude-standard --directory -z` and drops entries ending in `/`. `git add -A` in Task 6 never includes ignored files, so nothing is sent twice. An install that would replace a file copies the old one into the undo folder first. The system `ClaudeHome` runs `claude auth status --json`. The fake answers `auth status`, keeps an `<id>.jsonl` per conversation under `FAKE_CLAUDE_PROJECTS_DIR` when set, and then refuses `--resume` of a missing one as `resume-gone.jsonl` shows. Images and terminal logs travel as files beside the records.

- [ ] **Step 1:** Tests: `env_goes_and_node_modules_stays`; `keys_never_go_and_are_named` (`cert.PEM`, `a.p8`); `too_big_is_named` (5 MB + 1 byte; the file that passes 50 MB in all); `a_link_is_left_out`; `a_conversation_lands_under_the_new_folder_with_its_side_files`; `a_chat_without_a_conversation_is_no_error`; `undo_puts_back_an_older_conversation_and_env`; `records_round_trip` (items, images, terminals' history, drafts, issue and pull links, Remote Control off, pin); `records_replace_the_older_copy_on_the_way_back`; `an_id_of_another_session_is_a_clash`; `status_reads_only_two_fields` (the parsed struct has no others).
- [ ] **Step 2:** Run `cargo test -p feresa-core --test carry_rest`, fail, implement, pass. Commit `Carry ignored files, conversations and Feresa's records`.

### Task 8: Devices in the core

**Files:** Create `devices.rs`, `handlers/devices.rs`, `moves/wire.rs`. Modify `lib.rs` (`CoreConfig::links: Option<Arc<dyn Links>>`, `Core::devices`), `main.rs` (`IrohLinks { bind: Lan }`, or `Loopback` when a debug build has `FERESA_LINK_LOOPBACK=1`), `handlers/mod.rs`. Test `crates/core/tests/devices.rs` with `tests/common/pair.rs` (two cores on one `memory::Network`).

**Produces:**

```rust
impl Devices {
    pub(crate) async fn ask(&self, to: &DeviceId, ask: Ask) -> Result<Answer, Unreachable>;               // 10 s
    pub(crate) async fn send_part(&self, to: &DeviceId, part: Part, file: &Path, progress: impl Fn(u64)) -> anyhow::Result<()>;  // fails after 30 s without progress
    pub(crate) fn by_name(&self, name: &str) -> Option<Device>;   // ignores case; "the laptop" finds Laptop
}
pub enum Ask { Hello { version: u32, name: String }, Prepare(Prepare), Install { move_id }, Go { move_id }, Cancel { move_id }, WhatOf { move_id }, Epochs(Vec<(SessionId, u64)>) }
pub enum Answer { Hello { version: u32, name: String }, Prepared(Prepared), Installed { left_out: Vec<String> }, Live, Cancelled, MoveIs(MoveState), Epochs(Vec<(SessionId, u64)>), Refused(String) }
pub struct Part { pub move_id: MoveId, pub name: String, pub bytes: u64, pub sha256: String }
```

The key is `device.key` in the data folder (32 random bytes, made at the first `pair_start`). With no such file, the core starts no link. The device's name defaults to the computer's name. A different `LINK_VERSION` refuses everything but `Hello`, with "Update Feresa on Laptop first." or "…on this device first." for the lower one. Only `[A-Za-z0-9._-]` part names are accepted, so none can climb out of the staging folder.

- [ ] **Step 1:** Tests: `nothing_listens_before_the_first_pairing`; `two_cores_pair_when_both_say_the_digits_match`; `a_no_on_either_side_pairs_nothing`; `pairing_closes_after_two_minutes` (paused time); `a_restart_keeps_the_pair_and_comes_online`; `unpair_cuts_it_off_and_is_refused_during_a_move`; `an_older_link_version_is_named`; `a_part_named_with_dots_and_slashes_is_refused`; `a_part_with_a_wrong_hash_is_refused`.
- [ ] **Step 2:** Run `cargo test -p feresa-core --test devices`, fail, implement, pass. Commit `Pair devices and talk to them from the core`.

### Task 9: The move

**Files:** Create `moves/{check,send,receive}.rs`, `handlers/moves.rs`. Modify `moves/mod.rs`, `lib.rs`, `threads/notices.rs`. Test `crates/core/tests/moves.rs`.

**Consumes:** everything above. **Produces:**

```rust
pub(crate) async fn check(core: &Arc<Core>, session: &SessionId, to: &DeviceId, from_chat: Option<&ThreadId>) -> Result<MoveCheck, RpcError>;
pub(crate) async fn start(core: &Arc<Core>, params: SessionMoveParams) -> Result<Move, RpcError>;   // `bad_request` naming what is still to be answered
pub(crate) fn turn_ended(core: &Arc<Core>, session: &SessionId);                                    // from ThreadTask, starts a waiting move once quiet
pub(crate) async fn cancel(core: &Arc<Core>, session: &SessionId) -> Result<Empty, RpcError>;       // only while Waiting
```

Steps, states and the failure table are the spec's "The move"; follow them exactly. Fixed here:

- The sender saves its state before each ask. `store::moves::hand_over` then `store.back_up()` come before `Go`.
- The receiver stages into `<data>\incoming\<move id>\` and saves its undo record there before each change. The proof start sets `continue_interrupted: false`, `mcp: None` and never sends `RemoteControl`; it counts as proved once `initialize` is answered (`Output::Program` or `Commands`), and fails on `Exited` or after 60 s. Its agent has exited before `Installed` is answered.
- On `Go`: `records::write`, `back_up`, delete what was set aside, answer `Live`, then start. A second `Go` for a live move answers `Live` and does nothing else. `Go` for an undone or unknown move answers `Refused`.
- Continuing message: "This session moved from {from} to {to}. Its folder is now {new} (it was {old}). {Stopped: …}{Left out: …}{continue_with}". Without `continue_with` it is kept with the chat and put ahead of the owner's next message. The chat shows a notice "Moved here from {from}."
- On failure the sender unlocks, cut-off turns carry on here, a notice says why, and `alert(AlertKind::Failed)` goes out.
- Suggested folder: the same path when its drive exists, else `<home>\Feresa\<name>`; one that exists and is not empty is refused.

- [ ] **Step 1:** Happy paths, two cores and the fake `claude`: `a_worktree_session_moves_and_answers_there`; `a_folder_session_moves`; `a_missing_project_asks_for_its_folder_then_arrives`; `a_cut_off_turn_carries_on_there_and_queued_messages_follow`; `other_chats_wait_or_stop`; `a_question_or_busy_terminal_cannot_wait`; `another_sessions_turn_in_the_folder_can_only_wait`; `an_owner_message_cancels_a_waiting_move`; `there_and_back_again`; `a_second_move_answers_conflict`; `the_note_goes_with_the_next_message_when_there_is_nothing_to_go_on_with`.
- [ ] **Step 2:** Refusals with nothing stopped: signed out, older Claude Code, no room on the disk, offline, a clash, each `refuse_reason`. Each asserts the agent's pid is unchanged.
- [ ] **Step 3:** Failure at every step: one table-driven test that cuts the network, or drops the reply, or fails the receiver, at each ask and part. After each: exactly one core has `runs_here`, the receiver's folders, refs, conversations and rows equal a snapshot from before, and `incoming` is empty. Plus `a_sleeping_receiver_fails_the_move_within_30_s` (paused time).
- [ ] **Step 4:** Run `cargo test -p feresa-core --test moves`, fail, implement, pass. Commit `Move a session to another device`.

### Task 10: Restarts, restored backups and taking a session back

**Files:** Modify `moves/{mod,send,receive}.rs`, `devices.rs`, `lib.rs`. Test `crates/core/tests/move_recovery.rs`.

**Produces:** `pub(crate) fn recover(core: &Arc<Core>)` (called in `start` before `threads.recover`), `pub(crate) async fn take(core, session: &SessionId) -> Result<Session, RpcError>`, `pub(crate) async fn meet(core, peer: &DeviceId)` (on `Online`).

Rules: an outgoing move not yet `Moved` is cancelled and unlocked at start. A `Moved` one repeats `Go` every 5 s while the peer is online. An incoming one asks `WhatOf` on `Online`: `Moved` means go, `Cancelled` or unknown means undo. `take` sets `Here` with epoch + 1. `meet` compares epochs of shared sessions: the lower side that thinks it is `Here` freezes and becomes `Moved`; equal epochs with both `Here` keep the one whose move record says `Live`, else the one asked.

- [ ] **Step 1:** Tests: a restart of each core in each saved state (table-driven, same end check as Task 9 step 3); `a_backup_from_before_the_move_does_not_run_it_twice` (restore the sender's older database, meet, one stays); `the_go_is_repeated_until_answered`; `take_makes_it_run_here_and_the_other_locks_when_they_meet`; `the_locked_copy_keeps_its_files`; `a_late_go_after_cancel_does_nothing`.
- [ ] **Step 2:** Run `cargo test -p feresa-core --test move_recovery`, fail, implement, pass. Commit `A move survives restarts, and the owner can take a session back`.

### Task 11: Asking Claude

**Files:** Modify `mcp.rs`, `crates/protocol/src/drafts.rs` (tool name constant beside the others), `feresa-fake-claude.rs`, `handlers/moves.rs`. Test `crates/core/tests/mcp.rs`.

Tool `move_session { device?, running?: "wait"|"stop", project_folder?, continue_with? }`, not in `--allowedTools`. Description, exactly: "Move this session, with its chats and files, to another of the owner's paired devices, where it carries on. Only when the owner asks. Never choose the device: without one, this lists them for you to ask the owner. Pass continue_with with what is left to do." Server instructions gain: "When the owner asks to move this session to another device, call move_session."

Answers: no or unknown device, the list with on/off and "Ask the owner which one."; something running, the list and "Ask the owner whether to wait or stop."; missing project, size and folder and "Ask the owner if that folder is right."; accepted, "The move starts when this turn ends. End your turn now."; a problem, its sentence. The fake answers `move to <device> [wait|stop]` by calling it.

- [ ] **Step 1:** Tests: one per answer above; `one_other_device_is_still_asked_about`; `the_move_starts_only_after_the_turn_ends` (the asking turn ends `Completed`); `the_tool_is_not_pre_allowed`; the token figure for decisions §3 (characters of the tool and line, divided by four) printed by the test.
- [ ] **Step 2:** Run `cargo test -p feresa-core --test mcp --test moves`, fail, implement, pass. Commit `Claude moves its session when the owner asks`.

### Task 12: The window

**Files:** Create `docs/ui/devices-round-1.html` (first, for the owner's pick), then `apps/desktop/src/devices/{DevicesPage,MoveCard,MoveDialog,MovedBar}.tsx`, their CSS and `devices.test.tsx`, `src/state/devices.ts`. Modify `App.tsx`, `shell/Sidebar.tsx`, `chat/ChatView.tsx`, `state/app.ts`, `state/notify.ts`.

- [ ] **Step 1:** Samples with the window's real styles, about three options each: where Devices opens from, the Devices page (empty, pairing with digits, two devices, not found with the firewall help), the move card (waiting, sending, done, failed), a moved session's row and bar, an arriving session. Show the owner and wait for the pick. No other step waits on this but step 3.
- [ ] **Step 2:** `state/devices.ts`: `createDevices(conn)` with `devices()`, `moveOf(sessionId)`, and calls for every Task 1 method; reloads both lists on reconnect. Tests on the fake connection.
- [ ] **Step 3:** Build the picks. The card shows for `moveOf(session)` in the chat that asked, or the front chat; "You can shut this PC down" only in `Done`. `Moved` and `Arriving` replace the message box with the bar; its button asks first, warning that the other device may have newer work. **Move to…** in the session menu lists paired devices, offline ones disabled, then asks what `move_check` returns. A typed draft stays in the box's store when the session locks.
- [ ] **Step 4:** Tests: `the_card_follows_the_phases`; `done_is_the_only_phase_that_says_shut_down`; `a_moved_session_has_no_message_box`; `use_here_again_asks_first`; `an_arriving_session_is_not_selected`; `the_dialog_asks_wait_or_stop_and_the_folder`; `an_offline_device_cannot_be_picked`; `the_digits_need_a_yes_on_this_side`; `a_draft_survives_the_lock`.
- [ ] **Step 5:** `npm run typecheck`, `npm test`, `npx vite build`, `npm run measure`. Expected: PASS. Commit `Devices, moves and moved sessions in the window`.

### Task 13: End to end, docs and shipping

**Files:** Create `tools/move-e2e.mjs` (on `tools/e2e-lib.mjs`). Modify `docs/{brief,decisions,progress}.md`. Delete the spec, this plan and the samples.

- [ ] **Step 1:** `move-e2e.mjs`: two debug cores with their helpers, scratch data, backup and project folders under `%TEMP%`, `FERESA_LINK_LOOPBACK=1`, paired by `device.pair_address`; a real move with the fake `claude`; quit the first core; the second answers a message. Kills only pids it started, finishes within a minute.
- [ ] **Step 2:** Idle check in the same script: a core that never paired has no UDP socket; a paired idle core stays under 0.2 % CPU over 20 s and holds no connection outside `127.0.0.1`.
- [ ] **Step 3:** Docs as the spec's "Code this touches" lists them; decisions §16's rendezvous line replaced; `progress.md` gains pairing, the firewall and Private network steps, and the owner's hand check on the two devices.
- [ ] **Step 4:** The `ship` skill: all checks, a pull request that refers to #38 without closing it (parts 2 and 3 remain), fresh Opus reviewers, merge, stage.
- [ ] **Step 5:** With the owner: the real check on the PC and the laptop. If the Wi-Fi keeps them apart, the VPS relay gets its own small plan.
