#if DEBUG
import FeresaLink
import SwiftUI

/// `-Screen <name>` opens a debug build on made-up data, for the simulator's pictures.
enum DemoScreen: String {
    case home, calm, cardworking, working, quiet, away, chat, question, plan, devices, pair, joined, card, unsent, sheet, cards, proposals, chats, new, issues
    case held, heldhome, heldwaits
    case folded, waits, browser, taken, terminal, fullscreen, changes, diff
    case turns, thinking, compacting, rewound, rewind, videos
    case nonotify, nonotifydevices
    case laptopoff, files, send, sendgone, nofiles, filesaway, filesoff, landed, folders, share, sharecopying, shareunpaired

    static var asked: DemoScreen? { UserDefaults.standard.string(forKey: "Screen").flatMap(DemoScreen.init) }

    func show(_ model: Model) {
        // `-KeepOrder YES` leaves Quiet as the last start had it.
        if !UserDefaults.standard.bool(forKey: "KeepOrder") { model.quietOrder = QuietOrder() }
        let scene = switch self {
        case .filesaway: "away"
        case .laptopoff, .filesoff: "laptop_off"
        case .nonotify, .nonotifydevices: "no_notify"
        case .fullscreen: "full_screen"
        case .taken: "taken"
        case .calm, .working, .quiet, .away, .chat, .question, .plan, .unsent, .cards, .proposals: rawValue
        case .turns, .thinking, .compacting, .rewound: rawValue
        case .held, .heldhome, .heldwaits: "held"
        case .rewind: "turns"
        case .videos: "quiet"
        case .folded: "turns"
        case .sheet, .browser, .terminal, .changes, .diff, .new, .issues, .files, .send, .sendgone, .nofiles, .folders, .landed: "working"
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
        model.show(demo, cards: self == .card || self == .cardworking)
        let thread = demo.chat.threadId
        switch self {
        case .waits, .heldwaits:
            model.go(to: .files)
            model.later = []
        case .browser, .taken, .terminal, .fullscreen, .changes, .diff:
            model.path = [.chat(thread: thread)]
            model.inside[thread] = [.browser, .taken].contains(self) ? .browser : self == .changes || self == .diff ? .changes : .terminal
            model.changed[thread] = demo.files
            if self == .diff, let file = demo.files.first { model.path.append(.file(thread: thread, path: file.path)) }
        case .chat, .held, .unsent, .cards, .proposals, .sheet, .folded, .turns, .thinking, .compacting, .rewound, .rewind:
            model.path = [.chat(thread: thread)]
        case .videos:
            model.path = [.chat(thread: thread)]
            model.showVideos(in: thread)
        case .question, .plan:
            let item = demo.chat.rows.compactMap { row in
                if case .ask(let ask) = row.body { ask.itemId } else { nil }
            }.last
            model.path = [.ask(thread: thread, item: item ?? "")]
        case .devices, .nonotifydevices: model.go(to: .devices)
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
