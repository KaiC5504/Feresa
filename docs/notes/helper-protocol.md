# The helper protocol

The wire between `feresa-core` and `feresa-helper`, and the tape files the core keeps. Code:
`crates/helper-protocol` (crate `feresa_helper_protocol`). What the owner decided about the helper is in `docs/decisions.md` §14.

What must never change:

- the frame header, Hello and Welcome (byte for byte; `tests/samples/{header.bin,hello-v1.bin,welcome-v1.bin}`);
- tape format 1 (`tests/samples/tape-v1.tape`) must stay readable by the next core version.

The tests compare against those samples. They are written once and never regenerated: a test that
fails on them means the change broke compatibility, not that the sample is stale.

## Frames

Every message each way is one frame:

| bytes | field | |
|---|---|---|
| 4 | length | `u32` LE: the bytes after this field (kind + child + body), at most 1 MiB (`MAX_FRAME`) |
| 2 | kind | `u16` LE |
| 8 | child | `u64` LE: the child number the message is about, 0 when none |
| length − 10 | body | |

A reader checks the length before reading anything after it, and refuses one over 1 MiB or under
10. Kinds below 256 carry a JSON object. Kinds 256 and up are binary: the body is a `u32` LE
length, a JSON header of that length, then the payload bytes.

JSON bodies may gain fields; a reader ignores fields it does not know. Fields are never removed or
renamed within a protocol version.

## Handshake and versions

The core sends Hello first; the helper answers Welcome, or Error then closes the pipe. A core that
only waits for its turn sends Prepare instead ("Handing over to another build"), answered by Prepared.

- **Hello** (kind 1, child 0): `{"magic":"feresa-helper","versions":[min,max],"token":"…","data_dir":"…"}`.
  `token` is the one in `helper.json`.
- **Welcome** (kind 2, child 0): `{"version":v,"helper_build":"…","pid":n,"children":[ChildInfo…]}`.
  `version` is the highest version both ranges hold (`negotiate`); `helper_build` is the first 16 hex
  of the SHA-256 of the helper's own exe.
- **ChildInfo**: `{"key","child","pid","tag","alive","first_kept","last_seq","console"}`. `first_kept`
  is the first seq the helper still holds, `last_seq` the last it made, `console` is `[cols,rows]` for
  a console child and `null` otherwise.

No common version: Error `version`. Wrong magic, token or calling program: Error `refused`.

This build speaks `PROTOCOL = [1, 3]`. Version 2 added HandOver and TakeMainName, version 3 Prepare
and Prepared; everything else is as in 1, and a core sends none of them to a helper that does not
speak their version. Every core speaks the current helper protocol and the one
before, so an ordinary update never waits for the helper.

## Core to helper

| kind | name | child | body |
|---|---|---|---|
| 1 | Hello | 0 | above |
| 3 | Spawn | 0 | `{"key","mode","exe","args","cwd","env","input","tag"}` |
| 6 | CloseStdin | child | `{}` |
| 7 | Resize | child | `{"cols","rows"}` |
| 8 | Kill | child | `{}` |
| 9 | Replay | child | `{"from_seq"}`: send what is kept from that seq, then go live |
| 10 | Consumed | child | `{"seq"}`: flow control |
| 11 | Saved | child | `{"seq"}`: records up to it are in the core's files and their effects in its database; forget them |
| 12 | Detach | 0 | `{}`: leaving on purpose, keep every child. It counts also when the core closes the pipe right after it |
| 13 | Shutdown | 0 | `{}`: end every child, wait up to 5 s per tree, exit |
| 18 | HandOver | 0 | `{}`, since 2: pass every child to the helper in the core's install folder |
| 19 | TakeMainName | 0 | `{}`, since 2: the helper with the main name is gone, so take it |
| 20 | Prepare | 0 | as Hello and in its place, since 3: start the next helper now, for a HandOver to come |
| 256 | Write | child | header `{"after","tag","last"}`, payload: the bytes for stdin |

Spawn fields:

- `key`: a uuid the core picks; Spawned and SpawnFailed name it.
- `mode`: `{"kind":"piped"}` or `{"kind":"console","cols":120,"rows":30}`.
- `exe`, `args`, `cwd`: strings. `env`: the whole environment as `[["NAME","value"],…]`.
- `input`: base64; written to the child right after it starts (a console's cursor answer).
- `tag`: the core's own bytes, at most 64 KiB, given back in Welcome.

Write fields: `after` is how many stdout bytes the core had used when it made the write. `tag` is
the core's, at most 4 KiB. Empty bytes are a note: nothing reaches stdin, but it goes on the
record. A write over 960 KiB (`MAX_WRITE_CHUNK`) goes as several Writes with the same `after` and
`tag`, `last: false` on all but the final one (`write_chunks`); the helper echoes each one as it came,
so the core rejoins them the same way (`ChunkJoiner`).

## Helper to core

| kind | name | child | body |
|---|---|---|---|
| 2 | Welcome | 0 | above |
| 4 | Spawned | the new child's number | `{"key","pid"}` |
| 5 | SpawnFailed | 0 | `{"key","message","not_found"}`; `not_found` when the exe does not exist |
| 14 | Error | the child, or 0 | `{"child","code","message"}`; `child` is `null` when about no child |
| 15 | Replaced | 0 | `{}`: another core connected; this connection ends |
| 16 | StdinClosed | child | record `{"seq","at_ms"}` |
| 17 | Exit | child | record `{"seq","at_ms","code","stderr_tail"}`; `code` is `null` when there is none |
| 21 | Prepared | 0 | `{}`, since 3: the next helper runs and waits |
| 257 | Out | child | header `{"seq","at_ms","offset"}`, payload: stdout bytes |
| 258 | In | child | header `{"seq","at_ms","after","tag","last"}`, payload: the bytes written |

Error codes (`codes`): `version`, `refused`, `no_such_child`, `stdin_queue_full` (the core ends the
agent), `stdin_closed`, `too_large`, `bad_message`, `not_handed_over` (the helper goes on as before).

## Records

Each child has one record stream, numbered from seq 1 with no gaps; `at_ms` is the helper's clock
in Unix milliseconds when the record was made.

- **Out**: up to 64 KiB of stdout, `offset` = where it starts in the child's whole output. Lines are
  not respected: one line can span many Outs.
- **In**: the echo of an accepted Write, in the order Writes were accepted, with that Write's
  `after`, `tag`, `last` and bytes.
- **StdinClosed**: after every queued write has gone.
- **Exit**: the root process exited. The helper read output for 250 ms more, ended what was left of
  the tree, and reports the code and the last 64 KiB of stderr (lossy UTF-8).

## Limits

| constant | value | |
|---|---|---|
| `MAX_FRAME` | 1 MiB | a frame's length field |
| `MAX_OUT` | 64 KiB | one Out |
| `MAX_WRITE_CHUNK` | 960 KiB | one Write's bytes |
| `MAX_SPAWN` | 256 KiB | a Spawn body; past it the frame is refused (`too_large`) |
| `MAX_SPAWN_TAG` | 64 KiB | a Spawn tag |
| `MAX_WRITE_TAG` | 4 KiB | a Write tag |
| `WINDOW` | 8 MiB | record bytes sent for one child and not yet Consumed; sending pauses past it |
| `CHILD_UNSAVED` | 64 MiB | unsaved record bytes for one child; the helper stops reading it past this |
| `ALL_UNSAVED` | 256 MiB | the same over all children |
| `STDIN_QUEUE` | 16 MiB | stdin queued for one child; past it a Write gets Error `stdin_queue_full` |
| `STDERR_TAIL` | 64 KiB | the stderr kept for Exit |

Nothing is ever dropped at a limit: reading pauses and the child waits.

## The pipe and the files

- Pipe: `\\.\pipe\feresa-helper-<16 hex>` (`pipe_name`), the first 16 hex of the SHA-256 of the data
  folder's path made absolute, without a `\\?\` prefix, without trailing separators, lowercased,
  as UTF-8. Every spelling of one folder gives one name; Feresa and Feresa Dev get two.
- `helper.json` in the data folder (`HelperFile`): `{"pid","pipe","token","build","protocol":[min,max]}`,
  written to a temp file and renamed into place.
- `helper.lock` in the data folder: held by the running helper; one helper per data folder.
- A second helper, beside one that could not hand its children over, has `helper-2.json`,
  `helper-2.lock` and the pipe name with `-2` (`Slot`). New children start in the newer helper, and
  the core speaks to both. Child numbers belong to one helper each. When the older one has no child
  left the core sends it Shutdown, then TakeMainName to the newer one.

## Handing over to another build

A core that waits for its turn beside the running one (`--next`) and brings another helper sends
Prepare on a connection of its own, which does not replace the running core. Step 1 below, the start
of the new program and its Ready are then over before any chat stands still. The new helper waits for
as long as that connection is open; when it closes without a hand-over, the helper ends it. Without
Prepare, or when the prepared one has died, HandOver does all of it.

A core whose own build differs from the running helper's sends HandOver. The helper starts the
`feresa-helper.exe` itself, with `--successor`, and speaks to it over that program's stdin and
stdout, so nothing else can ask for the children. The talk has a version range of its own, `HANDOVER`,
sent in the first message. Code: `crates/helper-protocol/src/handover.rs` for the messages (kinds 32
to 45, 288 and 289, plus the records, CloseStdin and Saved as above), `crates/helper/src/engine/pass.rs`
for what they do.

1. Each side first rebuilds a pseudoconsole of its own from its three handles and uses it. When that
   fails nothing is passed.
2. New: Ready with its versions and build. Old: Child with copies of the child's handles, and its
   unsaved records, while it still reads.
3. Old: parks its readers, then sends the records made since, Rest (offset, size, last seq), the
   unwritten Stdin and the Stderr tail of each child; then All, with the token and the last child
   number.
4. New: Holding once every child's records join up, and from then on it reads. Old: gives up the
   pipe and the lock, then Go. New: takes them, writes its own file over the old one's, then
   Serving.

A failure before Serving ends the new one and the old one goes on. The core gets `not_handed_over`
and starts a second helper beside it.

**The spare.** For `SPARE_SECS` (10 s) after Serving the old helper keeps its handles and reads
nothing. The new one tells it every record, Saved, stdin byte written, size and new child, in
order. When the new one dies in that time the old one takes the pipe name back and carries on, and
the core connects to it again without its agents noticing. Leave, sent at a Quit or before a
further hand-over, lets it go early.

Output is copied from the child's pipe, recorded and told to the spare, and only then taken off
the pipe (Took), so a death at any point neither loses nor doubles it. Stdin cannot be looked at
first: the piece under way when the new helper dies (up to 16 KiB) may reach the child twice.

## Tapes

The core appends every record it receives for an agent to `tapes/<key>.tape` in the data folder,
before it saves anything that depends on the record. The file is deleted once the child's exit is
saved. Tapes are never backed up and never logged: they hold raw agent output.

| bytes | |
|---|---|
| 12 | `feresa-tape\n` |
| 4 | format, `u32` LE: 1 |
| 4 | header length, `u32` LE |
| header length | JSON `{"key","tag"}` |
| then | record frames exactly as on the pipe, child number 0 |

A crash can leave the last frame half written. Reading stops there without an error
(`read_tape`), and a core carrying on the tape cuts it off before appending (`TapeWriter::reopen`).
A newer format is refused (`TapeError::Format`) and that chat falls back to kill and resume.
