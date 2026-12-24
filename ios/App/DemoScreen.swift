#if DEBUG
import FeresaLink
import SwiftUI

/// `-Screen <name>` opens a debug build on made-up data, for the simulator's pictures.
enum DemoScreen: String {
    case home, working, quiet, away, chat, question, plan, settings, pair, joined, card, unsent, sheet, diff, cards, chats, new, issues

    static var asked: DemoScreen? { UserDefaults.standard.string(forKey: "Screen").flatMap(DemoScreen.init) }

    func show(_ model: Model) {
        let scene = switch self {
        case .working, .quiet, .away, .chat, .question, .plan, .unsent, .cards: rawValue
        case .sheet, .diff, .new, .issues: "working"
        case .home, .settings, .pair, .joined, .card, .chats: "needs_you"
        }
        if self == .pair || self == .joined { return }
        if self == .chats {
            model.showLateChats()
            if let thread = UserDefaults.standard.string(forKey: "Chat") { model.path = [.chat(thread: thread)] }
            return
        }
        let demo = demo(scene: scene)
        model.show(demo, card: self == .card)
        let thread = demo.chat.threadId
        switch self {
        case .chat, .unsent, .cards, .sheet, .diff: model.path = [.chat(thread: thread)]
        case .question, .plan:
            let item = demo.chat.rows.compactMap { row in
                if case .ask(let ask) = row.body { ask.itemId } else { nil }
            }.last
            model.path = [.ask(thread: thread, item: item ?? "")]
        case .settings: model.path = [.settings]
        case .new, .issues: model.path = [.newSession]
        default: break
        }
    }
}
#endif
