import SwiftUI

/// Where the bar on Home leads.
enum Place: CaseIterable {
    case home, files, devices
}

/// Where the bar inside a session leads.
enum SessionPlace: CaseIterable {
    case chat, browser, terminal, changes
}

/// A page that opens over the places of Home's bar.
enum Page: Hashable {
    /// The session of this chat.
    case chat(thread: String)
    /// A question or a plan on a page of its own.
    case ask(thread: String, item: String)
    /// What changed in one file, with the others a swipe away.
    case file(thread: String, path: String)
    case newSession

    func isAbout(_ thread: String) -> Bool {
        switch self {
        case .chat(let shown), .ask(let shown, _), .file(let shown, _): shown == thread
        case .newSession: false
        }
    }

    /// For the log.
    var name: String {
        switch self {
        case .chat(let thread): "chat \(thread)"
        case .ask(let thread, let item): "ask \(item) of \(thread)"
        case .file(let thread, _): "a changed file of \(thread)"
        case .newSession: "new session"
        }
    }
}

extension Model {
    func isAt(_ place: Place) -> Bool { path.isEmpty && self.place == place }

    /// To one of the bar's places, whatever is open over them.
    func go(to place: Place) {
        self.place = place
        if !path.isEmpty { path = [] }
    }
}
