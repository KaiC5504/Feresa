# The iPhone app and the phone link: design

Issue #8. A working file: it goes away with the change that builds the last stage. The owner's decisions are in `docs/decisions.md` §16.

Approved by the owner on 2026-12-22, with the round 2 picks and the notification rule below.

Marks: **[owner]** the owner decided it; **[call]** Claude's proposal, which the owner can change; **[trial]** not settled by stage 0 and to be tried where it is built.

## 1. What it is and why

An iPhone app that is a remote for the agents on the PC, from anywhere: see what needs an answer, answer it, read and reply, start a session, and be told when an agent needs the owner. **[owner]**

It is for one person with one PC. The owner has not said what the Claude app's Remote Control lacks, so the order below rests on a guess **[call]**: being told and answering quickly come first, then the full chat.

**Done means:** with the app closed and the phone locked, on mobile data, the owner sees that an agent waits, allows it, and the agent carries on.

**Not in it:** app tabs and games **[owner]**; terminals, deleting sessions or projects, discarding changes, GitHub pages, an iPad layout, a light theme, more than one PC per phone **[call]**.

**It fails if:** an answer looks sent but was not; a message is sent twice; someone holding the locked phone can approve a command; a new PC build breaks the phone app; or it needs another app installed.

## 2. What the owner sees

The samples are `docs/ui/iphone-round-1.html` to `iphone-round-3.html`. Island colours and night-sky marks from `tokens.css` and `StatusMark.tsx`, San Francisco as the font, dark only.

### Home: Needs you first [owner]

Four groups, empty ones left out:

| Group | What is in it |
|---|---|
| Needs you | every permission, question and plan that waits, oldest first |
| Working | sessions with a running turn or background agents, each with one live line ("Editing queue.rs") |
| Since you last looked | sessions that finished or failed and are unread |
| Quiet | the rest, newest activity first; archived ones are left out |

- A permission has Deny and Allow once on its card. A question or plan opens a page of its own with the same card the chat shows. **[call]**
- "Unread" is the PC's own mark, so reading a chat on either side clears it on both. Today the window marks the chat in front as read even when nobody is there. It will do so only after key or mouse input in the last 2 minutes, and otherwise at the next input, so a chat left open still shows on the phone. **[call]**
- A permission card shows everything the PC's own card shows: the full command, the file's path, or the tool's name.
- Answering changes the card at once to "Allowing…", and to its new state only when the PC has confirmed.

### Asking: in the chat [owner]

The permission is a card at the end of the chat with Deny, Allow once and, when Claude Code offers it, Allow for this session. The message box stays usable.

### Lock screen: Live card [owner]

- One card for all sessions: what waits, with Deny and Allow once in view, then up to two working sessions and "+3 more". The Dynamic Island shows the most pressing mark and a count.
- **Allow and Deny both need Face ID on a locked phone.** The owner wanted it for Allow; the trial showed iOS asks on Deny too, and the owner is fine with that **[owner]**. With Face ID it is a look at the phone.
- **Only what needs the owner's action notifies [owner]**: "Only those need my actions notify me else no need". A permission, a question or a plan notifies at once, also while the PC is in use; a tap opens it. Finished and failed never notify: they show on the card and on Home.
- **Ordinary notifications stand in for the card** whenever it cannot do the job (see Push). For a permission they carry Allow and Deny on a press and hold. There iOS lets Allow ask for Face ID and Deny work without it, as the owner wanted.
- iOS ends such a card after 8 hours. A new one starts when an agent next needs the owner or the app is opened, since a start without a banner is not possible. From 7 h 45 min on, what needs the owner starts a new card instead of updating the old one.
- The card starts when something first needs the owner, or when the app is open while agents work **[owner]**. The trial showed iOS drops a start that has no alert, and an alert because an agent merely started would break the rule above. Every other change to it is silent.
- iOS gives the open Dynamic Island 160 points, camera included, and cuts off the rest: the title sits beside the camera, the command takes one line, the buttons are small. The simulator's pictures leave the island out, so it is checked on the owner's iPhone.

### New session: own page [owner]

+ on Home opens a full page like the PC's start page: the projects as chips on top, room for a long message, then model, mode, Worktree and Send above the keyboard. They start on the last picks (never Plan, as on the PC). Send opens the new chat at once; what was typed is kept when the page is left. The sample's Issue chip, starting from a GitHub issue, comes with stage 3.

### In a chat: behind the title [owner]

- The chat shows messages, replies as formatted text, runs of steps as one line that opens, sub-agents, plans, questions, notices and pictures.
- A tap on the title opens a sheet: plan, changed files with their diffs (read only), what runs in the background, model, mode, Stop, and the session's other chats when it has more than one.
- A session opens on its most pressing chat: waiting, then running, then the newest.
- A failed chat has Retry, and a queued message has Send now, as on the PC.
- The attach button sends photos from the phone. Anything the phone cannot draw, such as an issue draft card, shows as one line with its title.

### Pairing: two stars [owner]

The PC shows a code; the phone's round camera reads it; a line joins the two stars. The PC then lists the phone by name with Remove. It is done once.

### PC out of reach: leave a message [owner]

- Home stays readable from what the phone saved, with a card on top: "Can't reach your PC" and when it was last seen.
- A message written then waits under "Waiting to send" and can be edited or deleted. It goes out when the app next reaches the PC. When Feresa starts on the PC it also wakes the phone to send it, which iOS may delay **[trial]**.
- Permissions cannot be answered while out of reach: the buttons are off, so nothing looks answered that is not.

### The PC stays awake [owner]

While Feresa runs (until Quit, its window open or closed) and a phone is paired, the PC does not go to sleep. The screen may still turn off. Choosing Sleep by hand still works.

### The PC's Phone page: its own page [owner]

A phone icon under the fin opens it, like the GitHub page. On the left the code to scan, which turns into the two joined stars and "Add another" once a phone is paired. On the right the paired phones, each with Remove, then the push key with Send a test and Change, and a line saying the PC stays awake.

### Settings on the phone: plain page [owner]

A button at the top of Home opens it: the PC and how it is connected; Notify me, Sound and Card on the lock screen; Face ID to open Feresa, off at first; Unpair this iPhone; the version.

### The app icon: night sky [owner]

The white fin over its line, on black that lightens towards the bottom, with a small constellation above it and faint stars. The same in light and dark mode.

## 3. Approaches

**How the phone talks to the core**

| Way | Good | Bad |
|---|---|---|
| 1. The window's own protocol, sent over the link | least to build | `hello` refuses any other protocol version, so every core change would lock the phone out until it gets a new build; and it opens terminals, deletes and discards to the phone |
| **2. A narrow protocol for the phone** (recommended) | its own version, which only grows; the phone can only do what is listed; smaller messages | the core must turn its items into the phone's rows |
| 3. The window's web page in an app | reuses the interface | ruled out by §16: a SwiftUI app |

**How the link gets into the app**

| Way | Good | Bad |
|---|---|---|
| 1. iroh's own Swift package | official, nothing to wrap | the protocol, retries and saved state are written a second time in Swift |
| **2. One Rust library of ours with iroh inside, called from Swift** (recommended) | both ends share the same types and tests, most of it testable on Windows; what §16 already says | we keep a small Swift bridge (uniffi) |

The owner left the technical choices to Claude, so this design goes with 2 and 2.

## 4. How it is built

```
iPhone                                                PC
SwiftUI app ─┐                                        ┌─ feresa-core ── helper ── claude
Live card  ──┼─ feresa-phone (Rust) ── iroh link ─────┤   phone module
Notification ┘                                        └─ push ── Apple ── iPhone
```

### Pieces

| Piece | What it does |
|---|---|
| `crates/phone-protocol` (new) | the messages between phone and core; serde only |
| `crates/phone` (new) | the phone's side: link, reconnecting, saved state, outbox; a static library with uniffi bindings; also builds and tests on Windows |
| `crates/core/src/phone/` (new) | the PC's side: endpoint, pairing, paired phones, turning items into rows, push, keeping awake |
| `ios/` (new) | XcodeGen project: the app, the Live Activity extension, the notification service extension |
| `scripts/mac.py` (new) | `sim`, `phone`, `stop`, as the `mac-mini` skill sets out |

The endpoint lives in the core, not the helper. A core update drops the link for about as long as the window stands still today, and the phone reconnects by itself.

### The link

- iroh 1.7 or later. Each side has a permanent key; the PC only accepts paired keys, and an unknown one is refused before any of its data is read.
- Two protocol names (ALPNs): `feresa/phone-pair/1`, open only while the code shows, and `feresa/phone/1`.
- It is apart from the link between the owner's computers (#38), with a key of its own: that one stays on the home network and never touches a relay, and the phone must work from anywhere.
- One long-lived stream carries JSON messages with a length in front; pictures and diffs go on streams of their own so they never hold up an answer.
- **Finding each other** uses iroh's public lookup service, which sees keys and relay addresses, never content.
- **Relays [call]:** iroh's public relays first. iroh has no way to rank relays (it picks the fastest), so listing the VPS beside them would send traffic through it. The VPS relay is therefore built only if the trial or daily use shows the public ones are not dependable, and then as a switch the core makes after the public ones have failed.
- On the phone iroh is built without `fast-apple-datapath`, which uses private Apple calls.
- **One connection for as long as the app runs**, shared by everything it sends. Two endpoints with one key push each other off the relay, and closing one can take seconds, so nothing waits for a close. A connection that was there before iOS paused the app is replaced, not reused.
- iOS stops an app's network soon after it leaves the screen, so the phone connects when opened and when a button or a push wakes it. It keeps no background connection.

### Pairing

1. The PC makes a one-time secret, valid 5 minutes and for one phone, and shows a code with its public key, a relay hint and the secret.
2. The phone connects by that key, so it cannot reach a stand-in, and sends the secret, its name and a push key it made (used to scramble notification text).
3. The PC stores the phone and closes the code. Reading the PC's screen is the proof, so the two need not be on the same Wi-Fi **[call]**; §16 says same network.

The phone's keys are in the Keychain, readable after the first unlock since a restart and never leaving the phone. The PC's key, the phones' push keys and the Apple push key are kept outside `feresa.db`, protected by Windows for the owner's account, and never logged. Losing them means pairing again.

Remove on the PC drops the connection at once, forgets the phone's keys and ends its card.

### The phone protocol

It starts at version 1 and only grows: unknown fields are ignored and an unknown row is shown by its title. Both sides say which version they speak and use the lower one, so an older phone app works with a newer core and the other way round. What the older side lacks is hidden, or says which side to update.

- **Home:** watch; answers with a snapshot, then changes.
- **Chat:** open with the last 60 rows, older rows, close, mark read, send, stop, set model, set mode; text that streams is gathered for 100 ms before it is sent.
- **Answers:** permission, question, plan; Retry and Send now.
- **Sessions:** create, with the first message in the same request, from an issue too; a project's open issues to pick from.
- **Details, when asked for:** plan, changed files, one diff, background tasks, the steps in a run, a picture.
- **Push:** the phone's tokens and whether its build uses Apple's test or live push service.

Rules:

- **Nothing is sent twice.** Send and create carry an id made on the phone. The core keeps each id with its result for 30 days and answers a repeat with the first result.
- **An answer names its item, and is confirmed by the item itself.** `thread.answer_approval` returns once the answer is queued, and of two at nearly the same moment the second is only logged. So the phone module waits for the item to change and replies with the decision it ended on. The shared handler and the window stay as they are.
- Every request goes through the same handlers the window uses, so the rules in §4 and §10 of the decisions hold for both.

### Push

- The core sends straight to Apple with the owner's push key (HTTP/2, a signed token renewed every 40 minutes). No server of ours is involved.
- **What Apple can read:** text is scrambled with the phone's push key. For ordinary notifications the service extension unscrambles it, which Apple documents. The Live card unscrambles its text inside its own extension, which Apple does not document but the trial showed to work. That extension cannot reach the Keychain (error -25291), so the card reads a copy of the push key from a file in an App Group, kept out of backups and locked until the first unlock after a restart. If that ever fails, the card says only "Feresa needs you", its button is Open, and the permission also comes as an ordinary notification with its text unscrambled and Allow and Deny on it.
- A card started by push can be updated and ended only with a token the phone sends back after iOS wakes the app, which took 2 to 4 seconds in the trial, once the owner has allowed Live Activities on the first card. Until that token arrives, and whenever Live Activities are switched off, what waits comes as ordinary notifications.
- Updates go out when something starts, waits, is answered or ends, not on every step. The limit is 4 KB, so a long command is cut on the card, with "…". **A cut command cannot be allowed from the card [call]**: the button becomes Open, so nothing is approved unseen.

### The Allow button

The button wakes the app in the background, without opening it. The app connects, sends the answer and waits for the PC to confirm; the card then changes. If that has not happened in 15 seconds the card says "Not sent. Open Feresa", and the permission stays open on the PC. The answer is kept on the phone until the PC confirms it, so one cut short by iOS goes again the next time the app runs; the PC ignores it if the item has been answered since. Allow and Deny are two separate actions so that each can have its own lock rule.

### Changes to the core and the window

- New window methods: start and stop pairing, list and remove phones, set and test the push key, and an event when any of these change. Follow the repo's rule for protocol numbers (now 4).
- Database schema 10: paired phones (key id, name, dates, push tokens) and the sent-id table.
- Push hooks into the place chats raise `thread.alert` (approval, question and plan only), and into session status changes for the card.
- Keeping awake uses a Windows power request with a readable reason, so `powercfg /requests` names Feresa.
- With no phone paired none of this runs: no endpoint, no lookup, no power request, so the idle and memory targets in §5 are untouched.

### The app

- iOS 26 or later **[call]**. Bundle ids `com.kaichuan.feresa`, `.live` and `.notify`. The name under the icon is always just Feresa **[owner]**. Development builds are a second app with their own ids (`com.kaichuan.feresa.dev` and the same two endings), so testing never replaces the owner's working app or its pairing. A shared keychain group for the app and the notification extension, and an App Group for the card.
- Saved on the phone, readable only after the first unlock: Home and the last 200 rows of the 20 newest chats.
- Debug builds take launch arguments that show every screen with made-up data, for simulator pictures.
- The repo is public: no key, token, team id, device id or machine name goes into it.

## 5. When something goes wrong

| What | What happens |
|---|---|
| Link drops in the middle of a chat | the text stays, a thin line says "Reconnecting", and the chat catches up from its last known row |
| Send, and no confirmation | the message stays marked "Sending" and is repeated with the same id |
| Permission answered on both sides | the first wins; the other shows the result |
| Push key missing, wrong or revoked | the PC's Phone page says so in words; the app works while open |
| Apple says a token is gone | the core drops it; the phone sends a new one when next opened |
| Phone app older than the core | it keeps working; what it does not know shows as a title |
| Core updates and hands over | the phone reconnects; what waited still waits |
| Core restarts without a handover | what waited has expired, as on the PC: the card says "Expired" and the chat shows what came of it |

## 6. Stages

Each stage but the trial is a pull request with fresh reviewers, then staged for the owner.

**0. Trial, done and thrown away.** A bare app and a small PC program on the owner's iPhone, not Feresa itself. Times are from the tap to the changed card.

| Question | Answer |
|---|---|
| Does iroh build into an iPhone app and reach the PC on mobile data? | Yes: 10 of 10, each in 1.7 to 1.9 seconds from nothing |
| Is the path direct or relayed? | It starts on the public relay and turns direct within about 3 seconds, on home Wi-Fi and on mobile data. Another Wi-Fi was not tried |
| Does Allow work from the lock screen with the app closed? | Yes: 5 of 5 in 1.5 to 1.8 seconds on Wi-Fi. On mobile data 10 of 10 arrived, but with the app closed they took over 10 seconds, before the one shared connection; not tried again there since |
| Does Deny need Face ID as well? | Yes |
| Can the card unscramble its text? | Yes, with its key in an App Group |
| Can the PC start, then update and end, the card with the app closed? | Yes |
| Can that start be silent? | No: Apple accepts it and no card appears |
| Do Allow and Deny on an ordinary notification reach the PC with the app closed? | Yes: 3 of 3 in 1.7 to 1.8 seconds on Wi-Fi, and 10 of 10 on mobile data with the app still in memory |
| Does a silent push send a waiting message? | It woke the closed app and the app reached the PC. A message itself was not tried, nor an app the owner had swiped away, which Apple says it does not wake |

**1. Link, pairing, Home, the live card and notifications.** Includes question and plan pages, a chat that can be read but not yet replied to, so every tap leads somewhere, the PC's Phone page and staying awake.
**2. The full chat.** Reply, stop, Retry, Send now, photos, the title sheet, saved chats.
**3. New session and messages that wait for the PC.**
**4. TestFlight**, so updates arrive without the Mac. It needs a release workflow, which waits for the owner's OK.

## 7. Checking it

- **On Windows, in CI:** the phone library and the core talk to each other in one process with relays off, against the fake `claude`: pairing, a refused stranger, an expired code, repeated sends, a dropped link, answers from both sides, a phone and a core of different versions. A fake Apple server checks every push: size, headers, scrambled text, and nothing that notifies unless it needs the owner.
- **On the Mac:** `mac.py sim` builds and takes pictures of every screen with made-up data.
- **On the owner's iPhone:** `mac.py phone`, for the lock screen, Face ID, mobile data and the camera, with numbered steps.
- Development uses a debug core with its own data folder under `%TEMP%`, never the owner's running Feresa, and the fake `claude`, so it costs no tokens.

## 8. What only the owner can do

One block at a time, with exact clicks when each is due.

| When | What |
|---|---|
| Before the trial | OK to install Rust with its iPhone targets on the Mac, in `~/.mac-dev/tools` (checked 2026-12-22: Xcode 27.2, XcodeGen and signing are there, Rust is not) |
| Before the trial | in the Apple developer portal: make a push key (the development build's three ids are registered from the Mac) |
| Before stage 1 is staged | the same for Feresa's own three ids |
| Each phone build | the iPhone on the same Wi-Fi as the Mac |
| Stage 1 | choose the push key file on the PC's Phone page |
| Stage 4 | the App Store Connect record and the GitHub secrets |

The push key should be limited to these two apps if the portal offers it, since it sits on the PC. A key may cover only Apple's test service or only the live one; Mac builds use the test one and TestFlight the live one, so stage 4 may need a second key.

## 9. Left to the builder

Message shapes and names, the HTTP/2 client, the table columns, how rows are kept in step with items, the SwiftUI view structure, the formatted-text renderer, and how often the phone retries.
