# iPhone App Stage 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** With the iPhone app closed and the phone locked, the owner sees that an agent waits, allows it, and the agent carries on; the app shows Home and readable chats, and the PC has a Phone page to pair from.

**Architecture:** `feresa-core` holds an iroh endpoint and acts as one more client of its own router, so every request goes through the window's handlers. It turns items into the phone's rows and pushes straight to Apple. The phone runs one Rust library (`feresa-phone`) under a SwiftUI app, a Live Activity extension and a notification service extension.

**Tech Stack:** Rust 1.100.1, iroh 1.7, uniffi 0.33, SolidJS, SwiftUI on iOS 26, XcodeGen, ActivityKit.

**Spec:** `docs/superpowers/specs/2026-12-22-iphone-app-design.md`. Owner's decisions: `docs/decisions.md` §16. Samples: `docs/ui/iphone-round-1.html` to `-3.html`. Working trial code to borrow from: `D:\Repos\Apps\feresa-phone-trial`.

## Global Constraints

- The repo is public: no key, token, team id, device id, host name or person's name in code, tests or commits.
- Never touch the owner's running Feresa, its data or its processes; stop only pids you started. Debug builds, the fake `claude`, data folders under `%TEMP%`.
- `crates/phone-protocol` only grows: unknown fields are ignored, an unknown row shows its title, an unknown request is answered `Unsupported`.
- With no phone paired and no code showing there is no endpoint, lookup, power request or push client.
- Only a permission, a question or a plan may carry an alert or a sound.
- Text sent to Apple is scrambled with the phone's push key; a push is at most 4096 bytes.
- One iroh connection per app run; nothing waits for an endpoint to close.
- The name under the icon is `Feresa` in every build.
- iroh: `default-features = false, features = ["tls-ring"]`; TLS uses ring everywhere.
- Comments say why, sparsely; no names, dates, history or excuses.
- Protocol 5 (window), schema 10.

## Review Focus

1. The same answer arriving twice, or from the phone and the window at the same moment: one decision, both told the same.
2. Two permissions waiting in one chat, one answered: the other still shows on Home and on the card.
3. The core restarting or handing over while something waits: the phone finds it again without a new alert.
4. A command longer than the card shows: the card offers Open, never Allow.
5. Opening Home, or a card arriving, must not mark a chat read.

---

### Task 1: The contract

**Files:** Create `crates/phone-protocol/` (`lib.rs`, `ask.rs`, `home.rs`, `chat.rs`, `pair.rs`, `push.rs`, `card.rs`), `crates/protocol/src/phone.rs`; modify `crates/protocol/src/{lib,rpc}.rs`, `Cargo.toml`, generated TypeScript.

**Produces:** every message below; the later tasks take the names from the code of this commit.

- `Request` {`Hello`, `WatchHome`, `OpenChat`, `OlderRows`, `CloseChat`, `Answer`, `SetPush`, `Unpair`}, `Reply`, `Event`, in frames of a big-endian `u32` length and JSON.
- `PairCode::{to_text, parse}`, `PairRequest`, `PairReply`.
- `HomeSession`, `Ask`, `Answer`, `Row`; `card::content(&[HomeSession]) -> Option<Card>`, used by both sides.
- Window methods `phone.status`, `phone.pair_start`, `phone.pair_stop`, `phone.remove`, `phone.set_push_key`, `phone.test_push`; event `phone.changed`.

- [ ] Tests first: `an_unknown_row_keeps_its_title`, `an_unknown_request_keeps_its_id`, `a_pair_code_survives_its_text`, `a_long_command_is_cut_and_says_so`, `the_card_puts_the_oldest_ask_first`, `an_idle_home_has_no_card`.
- [ ] Types and `card::content`; `cargo test -p feresa-phone-protocol -p feresa-protocol` passes.
- [ ] `cargo run -p feresa-protocol --bin export-bindings`; `npm run typecheck` passes with the fake answering the new methods.
- [ ] Commit.

### Task 2: The core's phone module: link, pairing, Home, chats, answers

**Files:** Create `crates/core/src/phone/{mod,link,pairing,home,rows,answers}.rs`, `crates/core/src/store/phones.rs`, `crates/core/src/handlers/phone.rs`, `crates/core/tests/phone.rs`; modify `threads/{mod,runtime}.rs` (`Command::Watch`: subscribe and snapshot without marking read), `store/migrations.rs` (schema 10: `phones`, `phone_sends`), `lib.rs`, `handlers/mod.rs`.

**Consumes:** Task 1; Task 3's `Secrets`, `Pusher`, `StayAwake` behind their signatures.

- `Phones::start(&Arc<Core>, router)`; the endpoint exists only while a phone is paired or a code shows. `CoreConfig::phone_net: PhoneNet` {`Off`, `Local`, `Internet`}, `Off` by default so tests and other cores never go online; `main.rs` sets `Internet`.
- An answer waits for its item to change, at most 10 s, and replies with the decision the item ended on. Its id and result are kept 30 days in `phone_sends`.
- Threads that are not idle are watched, so Home's live line and every waiting ask come from their items.

- [ ] Tests over a real core with relays off, a scripted agent and a bare iroh client: `a_code_pairs_one_phone_once`, `an_expired_or_wrong_code_is_refused`, `a_stranger_is_refused`, `home_shows_what_waits_and_what_works`, `watching_home_marks_nothing_read`, `opening_a_chat_marks_it_read`, `an_answer_reaches_the_agent_and_comes_back_decided`, `the_same_answer_twice_is_one_decision`, `the_window_and_the_phone_agree_on_who_was_first`, `two_asks_in_one_chat_are_told_apart`, `a_removed_phone_is_cut_off_at_once`, `text_streams_as_appends`, `an_older_phone_is_answered_in_its_version`, `asks_survive_a_restart_of_the_core`, `no_phone_means_no_endpoint`.
- [ ] Implementation; `cargo test -p feresa-core` and clippy pass; commit.

### Task 3: The core's push, secrets and staying awake

**Files:** Create `crates/core/src/phone/{push,cards,secrets,awake}.rs`, `crates/core/tests/phone_push.rs`.

**Produces:**
- `Secrets::open(data_dir) -> anyhow::Result<Secrets>`: the PC's key, each phone's push key and the Apple key in `phone.keys`, protected with DPAPI for this Windows account.
- `Apple::new(base: Option<String>)`, `send(&PushKey, &AppInfo, token, &Push) -> Result<(), PushError>`; `PushError::{Gone, KeyRefused(String), TooLong, Unreachable(String)}`; the signed token is renewed every 40 minutes.
- `cards::Plan::next(&mut self, home: &[HomeSession], phone: &PushSetup, now_ms) -> Vec<Outgoing>`: pure, decides start, update, end or an ordinary notification.
- `StayAwake::set(bool)`: a Windows power request whose reason names Feresa.

- [ ] Tests: `only_what_needs_the_owner_alerts`, `a_new_ask_starts_a_card_with_an_alert`, `a_card_without_its_token_after_10_s_becomes_a_notification`, `cards_switched_off_use_notifications`, `an_answer_updates_silently`, `the_last_agent_done_ends_the_card`, `an_old_card_is_replaced_by_the_next_ask`, `the_same_ask_alerts_once`, `a_gone_token_is_dropped`, `a_refused_key_says_so`, `apple_sees_no_chat_text`, `every_push_fits_4096_bytes`, `secrets_survive_reopening_and_are_not_plain_text`.
- [ ] Implementation against a fake Apple server; clippy; commit.

### Task 4: The window: the Phone page and read marks

**Files:** Create `apps/desktop/src/phone/{PhonePage.tsx,PhonePage.css,store.ts,PhonePage.test.tsx,store.test.ts}`; modify `App.tsx`, `shell/Sidebar.tsx`, `state/app.ts`, `client/fake.ts`.

Follow sample round 3, "Phone on the PC", A. Choosing a push key uses Feresa's picker; a file not named `AuthKey_<id>.p8` asks for its Key ID.

- [ ] Tests: `the_code_shows_only_while_the_page_is_open`, `pairing_joins_the_stars`, `remove_asks_first`, `a_refused_push_key_says_why`, `the_phone_page_leaves_when_a_session_is_selected`, `a_chat_left_open_is_read_only_after_input_in_the_last_2_minutes`, `the_next_input_marks_it_read`.
- [ ] Implementation; `npm test`, `npm run typecheck`, `npm run measure` for the pages it touches; commit.

### Task 5: The phone's library

**Files:** Create `crates/phone/` (`lib.rs`, `link.rs`, `saved.rs`, `chat.rs`, `demo.rs`, `bindgen.rs`, `tests/loopback.rs`).

**Produces (uniffi):** `Phone::new(dir, key, push_key, app, listener)`, `pair(code, name)`, `connect()`, `paused()`, `open_chat`, `older`, `close_chat`, `answer(thread_id, item_id, answer, within_ms) -> AnswerResult`, `set_push`, `unpair`, `home() -> HomeView`, `card()`, `demo()`; `Listener::{home, chat, link}`.

- An unconfirmed answer is kept in `outbox.json` and sent again with the same id on the next connection.
- Home and the last chats are saved in `dir`, written whole and swapped in.

- [ ] Tests: `an_answer_cut_short_goes_again_with_its_id`, `a_paused_connection_is_replaced`, `home_is_readable_with_the_pc_away`, `two_calls_share_one_connection`, `a_damaged_save_is_started_over`, `nothing_waits_for_a_close`.
- [ ] Implementation; Swift bindings generate; commit.

### Task 6: The iPhone app

**Files:** Create `ios/{App,Live,Notify,Shared}/`, `ios/project.yml`, `scripts/mac.py`; `.gitignore`.

Screens: pairing (Two stars), Home (Needs you first), chat to read, question and plan pages, settings (Plain page), PC away; the card and Dynamic Island; the notification extension; the Night sky icon. Debug builds take `-Screen <name>` with the library's demo data.

- [ ] `mac.py sim` builds and takes a picture of every screen; each is compared with its sample.
- [ ] `mac.py phone` installs the development app; the owner checks the lock screen, Face ID, mobile data and the camera.
- [ ] Commit.

### Task 7: Together

- [ ] A debug core with the fake `claude` and the simulator app: pair, see an ask, allow it, watch the agent carry on.
- [ ] `docs/progress.md`, `docs/brief.md`, `docs/decisions.md` §16 say what stands; the samples and this plan go in the change that builds them.
- [ ] Every check, then a pull request with fresh reviewers (`ship` skill).
