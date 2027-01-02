#if DEBUG
import FeresaLink
import SwiftUI

/// `-Screen <name>` opens a debug build on made-up data, for the simulator's pictures.
enum DemoScreen: String {
    case home, calm, cardworking, working, quiet, away, chat, question, plan, devices, pair, joined, card, unsent, sheet, cards, proposals, chats, new, issues
    case held, heldhome, heldwaits
    case heldfine, heldfinehome, heldfinewaits, helddont, helddonthome, helddontwaits
    case heldunsure, heldunsurehome, heldunsurewaits, heldfailed, heldfailedhome, heldfailedwaits
    case folded, waits, browser, taken, terminal, fullscreen, changes, diff
    case turns, thinking, compacting, rewound, rewind, videos, select
    case nonotify, nonotifydevices
    case bins, remove, waiting, waitingoff
    case laptopoff, answeroff, files, send, sendgone, nofiles, filesaway, filesoff, landed, folders, share, sharecopying, shareunpaired

    static var asked: DemoScreen? { UserDefaults.standard.string(forKey: "Screen").flatMap(DemoScreen.init) }

    func show(_ model: Model) {
        // `-KeepOrder YES` leaves Quiet as the last start had it.
        if !UserDefaults.standard.bool(forKey: "KeepOrder") { model.quietOrder = QuietOrder() }
        let scene = switch self {
        case .filesaway: "away"
        case .laptopoff, .answeroff, .filesoff: "laptop_off"
        case .waitingoff: "waiting_off"
        case .nonotify, .nonotifydevices: "no_notify"
        case .fullscreen: "full_screen"
        case .taken: "taken"
        case .calm, .working, .waiting, .quiet, .away, .chat, .question, .plan, .unsent, .cards, .proposals: rawValue
        case .turns, .thinking, .compacting, .rewound: rawValue
        case .held, .heldhome, .heldwaits: "held"
        case .heldfine, .heldfinehome, .heldfinewaits: "held_fine"
        case .helddont, .helddonthome, .helddontwaits: "held_dont"
        case .heldunsure, .heldunsurehome, .heldunsurewaits: "held_unsure"
        case .heldfailed, .heldfailedhome, .heldfailedwaits: "held_failed"
        case .rewind: "turns"
        case .videos, .bins, .remove: "quiet"
        case .folded: "turns"
        case .sheet, .browser, .terminal, .changes, .diff, .new, .issues, .files, .send, .sendgone, .nofiles, .folders, .landed, .select: "working"
        case .cardworking: "calm"
        case .home, .waits, .devices, .pair, .joined, .card, .chats, .share, .sharecopying, .shareunpaired: "needs_you"
        }
        if [.pair, .joined, .share, .sharecopying, .shareunpaired].contains(self) { return }
        if self == .chats {
            model.showLateChats()
            if let thread = UserDefaults.standard.string(forKey: "Chat") { model.path = [.chat(thread: thread)] }
            // Another chat takes its place, as a fork does.
            if let next = UserDefaults.standard.string(forKey: "Then") {
                Task {
                    try? await Task.sleep(for: .seconds(1))
                    model.path = [.chat(thread: next)]
                }
            }
            return
        }
        var demo = demo(scene: scene)
        if [.files, .send, .sendgone].contains(self), var third = demo.home.devices.first {
            (third.id, third.name) = ("demo-mac", "Mac mini")
            demo.home.devices.append(third)
        }
        if self == .select { demo.chat.rows = Self.longReply }
        model.show(demo, cards: self == .card || self == .cardworking, answered: self == .answeroff)
        let thread = demo.chat.threadId
        switch self {
        case .waits, .heldwaits, .heldfinewaits, .helddontwaits, .heldunsurewaits, .heldfailedwaits:
            model.go(to: .files)
            model.later = []
        case .browser, .taken, .terminal, .fullscreen, .changes, .diff:
            model.path = [.chat(thread: thread)]
            model.inside[thread] = [.browser, .taken].contains(self) ? .browser : self == .changes || self == .diff ? .changes : .terminal
            model.changed[thread] = demo.files
            if self == .diff, let file = demo.files.first { model.path.append(.file(thread: thread, path: file.path)) }
        case .chat, .held, .heldfine, .helddont, .heldunsure, .heldfailed, .unsent, .cards, .proposals, .sheet, .folded, .turns, .thinking, .compacting, .rewound, .rewind, .select:
            model.path = [.chat(thread: thread)]
            // `-Ends 4` has the compaction done after 4 seconds.
            let ends = UserDefaults.standard.double(forKey: "Ends")
            if self == .compacting, ends > 0 {
                Task {
                    try? await Task.sleep(for: .seconds(ends))
                    await model.endCompaction(in: thread)
                }
            }
        case .videos:
            model.path = [.chat(thread: thread)]
            model.showVideos(in: thread)
        case .question, .plan:
            let item = demo.chat.rows.compactMap { row in
                if case .ask(let ask) = row.body { ask.itemId } else { nil }
            }.last
            model.path = [.ask(thread: thread, item: item ?? "")]
        case .devices, .nonotifydevices: model.go(to: .devices)
        case .remove: model.removal = demo.home.sessions.first(where: \.safeToRemove).map { Removal(session: $0) }
        case .new, .issues: model.path = [.newSession]
        case .files, .filesaway: model.go(to: .files)
        case .send, .sendgone, .filesoff, .folders:
            model.go(to: .files)
            if self == .sendgone { model.files.demoPick(Files.demoGone) }
            if self == .filesoff { model.files.sendsTo = demo.home.devices.last?.id }
            model.files.isSending = true
        case .landed:
            model.go(to: .files)
            model.files.showLanded()
        case .nofiles:
            model.files.showNothing()
            model.go(to: .files)
            Task { await model.files.takeShares() }
        default: break
        }
    }

    /// A reply with everything Markdown has, and the message before it.
    private static var longReply: [Row] {
        let question = "Why do *failed* uploads vanish?\nThe log is in D:\\Work\\lighthouse\\logs\\uploads.log"
        let reply = """
            ## Failed uploads are tried again

            An upload was dropped as soon as its error came in. It now goes **back in the queue**, as `queue.rs` says \
            and [the docs](https://example.com/retries) explain.

            - A restart keeps the queue, and sends what was waiting in the order it was typed
            - Each try waits longer:
              - 1 second
              - then 2 and 4 seconds
            - After the third try the file is marked as *failed*

            ```rust
            let wait = Duration::from_secs(1 << tries);

            if tries < TRIES {
                queue.push_later(upload, wait);
            }
            ```

            ### What changed

            | File | Lines | State |
            |---|---|---|
            | `queue.rs` | +38 | done |
            | `store.rs` | +12 | done |

            1. Run the tests:

               ```powershell
               cargo test -p uploads --test retry
               ```
            2. Look at the log

            > A file that is gone is not tried again.

            ---

            | Setting | What it does | Where it is kept |
            |---|---|---|
            | `TRIES` | How often an upload is tried before it is marked as failed | `uploads/src/settings.rs` |
            | `WAIT` | The first wait, which doubles with each try | `uploads/src/settings.rs` |

            That is all.
            """
        return [
            Row(id: "why", atMs: 1, title: question, body: .you(
                text: question, pictures: 0, pictureIds: [], files: [], queued: false, given: false, worked: nil)),
            Row(id: "because", atMs: 2, title: "Failed uploads", body: .reply(text: reply, streaming: false, turn: nil)),
        ]
    }

    /// The share button's sheet, which the simulator has no other way to picture.
    var sharing: Sharing? {
        let made = Sharing(total: 4, photos: true, setup: .init(devices: [
            .init(
                id: "pc", name: "Studio", laptop: false,
                favourites: [#"C:\Users\Sam\Documents\Invoices"#, #"D:\Work\Screens"#]),
            .init(id: "laptop", name: "Travel laptop", laptop: true), .init(id: "mac", name: "Mac mini", laptop: false),
        ]))
        switch self {
        case .share: (made.state, made.copied, made.unread) = (.ready, 4, 1)
        case .sharecopying: made.copied = 2
        case .shareunpaired: made.state = .unpaired
        default: return nil
        }
        return made
    }
}
#endif
