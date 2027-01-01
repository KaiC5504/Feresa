import ActivityKit
import Foundation

/// The Live card. The PC pushes `ContentState` as `CardState` in `crates/phone-protocol/src/card.rs`, so the names
/// are the same there.
nonisolated struct FeresaCard: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        var kind: Kind
        var thread: String
        var item: String
        var waiting: Int
        var working: Int
        /// `CardWords`, scrambled.
        var sealed: String

        init(kind: Kind, thread: String, item: String, waiting: Int, working: Int, sealed: String) {
            self.kind = kind
            self.thread = thread
            self.item = item
            self.waiting = waiting
            self.working = working
            self.sealed = sealed
        }

        /// The push that ends a card says nothing about it, and iOS drops a push it cannot decode.
        init(from decoder: Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            kind = try values.decodeIfPresent(Kind.self, forKey: .kind) ?? .working
            thread = try values.decodeIfPresent(String.self, forKey: .thread) ?? ""
            item = try values.decodeIfPresent(String.self, forKey: .item) ?? ""
            waiting = try values.decodeIfPresent(Int.self, forKey: .waiting) ?? 0
            working = try values.decodeIfPresent(Int.self, forKey: .working) ?? 0
            sealed = try values.decodeIfPresent(String.self, forKey: .sealed) ?? ""
        }
    }

    enum Kind: String, Codable {
        case open, working

        init(from decoder: Decoder) throws {
            let name = try decoder.singleValueContainer().decode(String.self)
            self = Kind(rawValue: name) ?? .open
        }
    }

    var id: String
    /// The device it speaks for, as the link to it names it; nil from one that does not say.
    var device: String?
}

nonisolated struct CardWords: Codable {
    var title: String
    var detail: String
    var sessions: [Line]
    var more: Int
    /// The device's name, when the phone has several.
    var device: String?
    /// The session that waits.
    var asks: Line?

    struct Line: Codable {
        var title: String
        /// Nil from a device that tells no projects.
        var project: String?
        var icon: String?
        var plan: Steps?
    }
}

nonisolated enum OpenLink {
    static func to(thread: String, item: String, device: String?) -> URL? {
        guard !thread.isEmpty else { return nil }
        var parts = URLComponents()
        parts.scheme = "feresa"
        parts.host = "chat"
        parts.queryItems = [URLQueryItem(name: "thread", value: thread), URLQueryItem(name: "item", value: item)]
        if let device { parts.queryItems?.append(URLQueryItem(name: "device", value: device)) }
        return parts.url
    }

    static func read(_ url: URL) -> (thread: String, item: String, device: String?)? {
        guard url.scheme == "feresa", url.host() == "chat",
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let thread = items.first(where: { $0.name == "thread" })?.value else { return nil }
        return (thread, items.first { $0.name == "item" }?.value ?? "", items.first { $0.name == "device" }?.value)
    }
}
