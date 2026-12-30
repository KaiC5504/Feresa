#if DEBUG
import FeresaLink
import SwiftUI

/// `-Screen <name>` opens a debug build on made-up data, for the simulator's pictures.
enum DemoScreen: String {
    case home, working, quiet, away, chat, question, plan, settings, pair, joined, card, unsent, sheet, diff, cards, chats, new, issues
    case turns, thinking, compacting, rewound, rewind
    case nonotify, nonotifysettings
    case laptopoff, files, nofiles, filesaway, filesoff, landed, folders, share, sharecopying, shareunpaired

    static var asked: DemoScreen? { UserDefaults.standard.string(forKey: "Screen").flatMap(DemoScreen.init) }

    func show(_ model: Model) {
        let scene = switch self {
        case .filesaway: "away"
        case .laptopoff, .filesoff: "laptop_off"
        case .nonotify, .nonotifysettings: "no_notify"
        case .working, .quiet, .away, .chat, .question, .plan, .unsent, .cards: rawValue
        case .turns, .thinking, .compacting, .rewound: rawValue
        case .rewind: "turns"
        case .sheet, .diff, .new, .issues, .files, .nofiles, .folders, .landed: "working"
        case .home, .settings, .pair, .joined, .card, .chats, .share, .sharecopying, .shareunpaired: "needs_you"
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
        let demo = demo(scene: scene)
        model.show(demo, cards: self == .card)
        let thread = demo.chat.threadId
        switch self {
        case .chat, .unsent, .cards, .sheet, .diff, .turns, .thinking, .compacting, .rewound, .rewind:
            model.path = [.chat(thread: thread)]
        case .question, .plan:
            let item = demo.chat.rows.compactMap { row in
                if case .ask(let ask) = row.body { ask.itemId } else { nil }
            }.last
            model.path = [.ask(thread: thread, item: item ?? "")]
        case .settings, .nonotifysettings: model.path = [.settings]
        case .new, .issues: model.path = [.newSession]
        case .files, .filesaway, .filesoff, .folders:
            model.path = [.files]
            if self == .filesoff { model.files.unfolded = demo.home.devices.last?.id }
        case .landed:
            model.path = [.files]
            model.files.showLanded()
        case .nofiles:
            model.files.showNothing()
            model.path = [.files]
            Task { await model.files.takeShares() }
        default: break
        }
    }

    /// The share button's sheet, which the simulator has no other way to picture.
    var sharing: Sharing? {
        let made = Sharing(total: 4, photos: true, setup: .init(devices: [
            .init(id: "pc", name: "Studio", laptop: false), .init(id: "laptop", name: "Travel laptop", laptop: true),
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
