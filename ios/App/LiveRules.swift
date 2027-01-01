import Foundation

/// The order the owner gave the quiet projects, and the sessions inside each. What it does not know comes first.
nonisolated struct QuietOrder: Codable, Equatable {
    private(set) var projects: [String] = []
    private(set) var sessions: [String: [String]] = [:]

    var isEmpty: Bool { projects.isEmpty && sessions.isEmpty }

    static func arranged(_ ids: [String], by order: [String]) -> [String] {
        let known = Set(ids)
        let placed = order.filter(known.contains)
        let old = Set(placed)
        return ids.filter { !old.contains($0) } + placed
    }

    mutating func put(projects shown: [String]) { projects = Self.kept(shown, in: projects) }

    /// `all` are the project's sessions, also those that are not quiet now.
    mutating func put(sessions shown: [String], of project: String, all: Set<String>) {
        sessions[project] = Self.kept(shown, in: sessions[project, default: []].filter(all.contains))
    }

    /// One that does not show now, such as a session at work, keeps its place for when it is back.
    private static func kept(_ shown: [String], in order: [String]) -> [String] {
        let known = Set(order), moves = Set(shown)
        var next = shown.makeIterator()
        return (shown.filter { !known.contains($0) } + order).map { moves.contains($0) ? next.next() ?? $0 : $0 }
    }

    private static let key = "quietOrder"

    static func saved() -> Self {
        UserDefaults.standard.data(forKey: key).flatMap { try? JSONDecoder().decode(Self.self, from: $0) } ?? Self()
    }

    func save() { UserDefaults.standard.set(try? JSONEncoder().encode(self), forKey: Self.key) }
}

/// Rows below each other, one of which the finger holds.
nonisolated struct LiftedRows {
    var order: [String]
    let heights: [String: CGFloat]
    let held: String

    private func height(_ id: String) -> CGFloat { heights[id] ?? 0 }

    /// Where the held row is put down.
    var slot: CGFloat { order.prefix { $0 != held }.reduce(0) { $0 + height($1) } }

    /// The held row does not leave the others, wherever the finger goes.
    func kept(_ top: CGFloat) -> CGFloat {
        min(max(top, 0), max(0, order.reduce(0) { $0 + height($1) } - height(held)))
    }

    /// It changes places with a neighbour once it covers half of it.
    mutating func move(to top: CGFloat) {
        guard var at = order.firstIndex(of: held) else { return }
        var slot = slot
        while at > 0, top < slot - height(order[at - 1]) / 2 {
            order.swapAt(at, at - 1)
            slot -= height(order[at])
            at -= 1
        }
        while at < order.count - 1, top > slot + height(order[at + 1]) / 2 {
            order.swapAt(at, at + 1)
            slot += height(order[at])
            at += 1
        }
    }
}

/// What the terminal and the page decide without a screen.
nonisolated enum Keys {
    static let enter = "\r"
    static let escape = "\u{1b}"
    static let tab = "\t"
    static let backspace = "\u{7f}"
    static let interrupt = "\u{3}"

    enum Arrow: String { case up = "A", down = "B", right = "C", left = "D" }

    static func arrow(_ arrow: Arrow, ctrl: Bool = false) -> String {
        "\(escape)[\(ctrl ? "1;5" : "")\(arrow.rawValue)"
    }

    /// What a paste comes to: Return between its lines, and in parts as large as the PC takes at once.
    static func parts(_ text: String, most: Int = 60_000) -> [String] {
        let text = text.replacingOccurrences(of: "\r\n", with: enter).replacingOccurrences(of: "\n", with: enter)
        guard text.utf8.count > most else { return text.isEmpty ? [] : [text] }
        var parts = [""]
        var size = 0
        for letter in text.unicodeScalars {
            let its = UTF8.width(letter)
            if size + its > most {
                parts.append("")
                size = 0
            }
            parts[parts.count - 1].unicodeScalars.append(letter)
            size += its
        }
        return parts
    }

    /// A key pressed with Ctrl held, or the key itself where a terminal has no such code.
    static func withCtrl(_ key: String) -> String {
        guard key.unicodeScalars.count == 1, let code = key.unicodeScalars.first?.value else { return key }
        switch code {
        case 0x20: return "\u{0}"
        case 0x3f: return backspace
        case 0x40...0x5f, 0x61...0x7a: return UnicodeScalar(code & 0x1f).map { String($0) } ?? key
        default: return key
        }
    }
}

/// What turns one text into another when the cursor stands at its end.
nonisolated struct TextEdit: Equatable {
    var deleted = 0
    var typed = ""

    init(from old: String, to new: String) {
        let same = zip(old, new).prefix { $0 == $1 }.count
        deleted = old.count - same
        typed = String(new.dropFirst(same))
    }
}

nonisolated enum Address {
    /// The address for what was typed, or a search for it, as the PC's own address box reads it.
    static func read(_ typed: String) -> String? {
        let typed = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return nil }
        let lower = typed.lowercased()
        if ["http://", "https://", "file://", "about:"].contains(where: lower.hasPrefix) { return typed }
        let host = typed.prefix { !"/?#".contains($0) }
        if !host.isEmpty, !typed.contains(where: \.isWhitespace), !host.contains("@"), isSite(host.lowercased()) {
            return (isNear(host.lowercased()) ? "http://" : "https://") + typed
        }
        var search = URLComponents(string: "https://www.google.com/search")
        search?.queryItems = [URLQueryItem(name: "q", value: typed)]
        // A plus would be read as a space.
        return search?.string?.replacingOccurrences(of: "+", with: "%2B")
    }

    /// What fits the address row: the host, or the file's name.
    static func short(_ address: String) -> String {
        guard let url = URL(string: address) else { return address }
        if url.isFileURL { return url.lastPathComponent }
        guard let host = url.host(), !host.isEmpty else { return address == "about:blank" ? "" : address }
        let name = host.hasPrefix("www.") ? String(host.dropFirst(4)) : host
        return url.port.map { "\(name):\($0)" } ?? name
    }

    /// The same page, whatever its last slash and what comes after it.
    static func same(_ one: String, _ other: String) -> Bool {
        func bare(_ address: String) -> Substring {
            let page = address.prefix { !"?#".contains($0) }
            return page.hasSuffix("/") ? page.dropLast() : page
        }
        return bare(one) == bare(other)
    }

    private static func isSite(_ host: String) -> Bool {
        let parts = host.split(separator: ":", omittingEmptySubsequences: false)
        if parts.count == 2, Int(parts[1]) == nil { return false }
        guard parts.count <= 2, let name = parts.first, !name.isEmpty else { return host.hasPrefix("[") }
        if name == "localhost" || parts.count == 2 { return true }
        let labels = name.split(separator: ".", omittingEmptySubsequences: false)
        return labels.count > 1 && !labels.contains("") && (isNumbers(labels) || labels.last.map { Int($0) == nil } == true)
    }

    private static func isNumbers(_ labels: [Substring]) -> Bool { labels.count == 4 && labels.allSatisfy { UInt8($0) != nil } }

    /// On this network, where hardly anything has a certificate.
    private static func isNear(_ host: String) -> Bool {
        let name = host.hasPrefix("[") ? host[...] : host.prefix { $0 != ":" }
        return name.hasPrefix("[") || name == "localhost" || name.hasSuffix(".localhost") || name.hasSuffix(".local")
            || !name.contains(".") || isNumbers(name.split(separator: ".", omittingEmptySubsequences: false))
    }
}

nonisolated enum Output {
    /// The first of the last lines that fill about `most` rows of `cols` letters.
    static func fold(_ lengths: [Int], cols: Int, most: Int) -> Int {
        var rows = 0
        for (index, length) in lengths.enumerated().reversed() {
            rows += max(1, (length + cols - 1) / max(cols, 1))
            if rows > most { return min(index + 1, lengths.count - 1) }
        }
        return 0
    }

    /// Letters of a line, near enough for a very long one.
    static func length(_ text: String) -> Int { text.utf8.count > 4_000 ? text.utf8.count : text.count }

    /// How long a command took, or runs already.
    static func time(_ ms: Int64) -> String {
        let seconds = max(ms, 0) / 1000
        return switch seconds {
        case ..<10: String(format: "%.1fs", locale: Locale(identifier: "en_US"), Double(max(ms, 0)) / 1000)
        case ..<60: "\(seconds)s"
        case ..<3600: "\(seconds / 60)m \(seconds % 60)s"
        default: "\(seconds / 3600)h \(seconds % 3600 / 60)m"
        }
    }

    /// The program asks for something nobody should read over the owner's shoulder.
    static func asksForSecret(_ line: String) -> Bool {
        let line = line.trimmingCharacters(in: .whitespaces).lowercased()
        guard line.hasSuffix(":") || line.hasSuffix("?") else { return false }
        return ["password", "passphrase", "passcode", "secret", "token", "pin"].contains { word in
            line.split { !$0.isLetter }.contains(Substring(word))
        }
    }

    /// The commands to offer again, the last one first.
    static func again(_ commands: [String], most: Int = 8) -> [String] {
        var seen = Set<String>()
        let different = commands.reversed().filter { !$0.isEmpty && !$0.contains("\n") && seen.insert($0).inserted }
        return Array(different.prefix(most))
    }

    /// Columns a letter takes in a terminal.
    static func width(_ letter: Character) -> Int {
        guard let first = letter.unicodeScalars.first else { return 0 }
        switch first.value {
        case 0x1100...0x115f, 0x2e80...0x303e, 0x3041...0x33ff, 0x3400...0x4dbf, 0x4e00...0x9fff, 0xa000...0xa4cf,
             0xac00...0xd7a3, 0xf900...0xfaff, 0xfe30...0xfe6f, 0xff00...0xff60, 0xffe0...0xffe6, 0x1f300...0x1faff,
             0x20000...0x3fffd: return 2
        default: return first.properties.isEmojiPresentation || letter.unicodeScalars.contains("\u{fe0f}") ? 2 : 1
        }
    }
}

/// How far a page went under the finger beyond what its picture shows, in points of the page.
nonisolated struct PageDrag: Equatable {
    private(set) var ahead: Double = 0
    /// What of it the PC has yet to hear.
    private var unheard: Double = 0
    /// Which way the page went no further.
    private var end = 0.0

    var isHeard: Bool { unheard == 0 }

    mutating func move(_ dy: Double, height: Double) {
        unheard += dy
        // It would only come back again.
        if dy * end > 0 { return }
        ahead = min(max(ahead + dy, -height), height)
    }

    mutating func heard(_ dy: Double) {
        unheard -= dy
        if abs(unheard) < 0.5 { unheard = 0 }
    }

    /// The rest of what was dragged is in a later picture.
    mutating func picture() { (ahead, end) = (unheard, 0) }

    /// The PC heard all of it and no other picture came, so the page is at its end.
    mutating func settle() {
        guard ahead != 0 else { return }
        (end, ahead) = (ahead > 0 ? 1 : -1, 0)
    }
}

/// Which way the reader of a page goes, and since where. Down folds the bar, up and either end unfold it.
nonisolated final class Reading {
    struct At: Equatable {
        var offset: CGFloat
        var below: CGFloat
        var height: CGFloat
        var room: CGFloat
    }

    private var turned: CGFloat = 0
    private var last: At?

    /// `nil` leaves the bar as it is.
    func folds(at now: At, byHand: Bool) -> Bool? {
        let was = last ?? now
        last = now
        let moved = now.offset - was.offset
        if now.height != was.height || abs(moved) > now.room / 2 {
            // Rows came in above or below, or the page jumped: the reader is where they were.
            turned += moved
        } else if moved != 0, (moved > 0) != (was.offset > turned) {
            turned = was.offset
        }
        if now.below < 8 || now.offset < 8 { return false }
        guard byHand else { return nil }
        let gone = now.offset - turned
        if gone < -12 { return false }
        // Near the end it would unfold again at once, over and over under a reply that grows.
        return gone > 24 && now.below > now.room ? true : nil
    }
}

/// Sends one thing at a time, in the order they came, and joins what comes meanwhile. What waits behind one that
/// failed is dropped, as it would arrive with a hole before it.
@MainActor final class OneByOne<Thing> {
    private var waiting: [Thing] = []
    private var sending = false
    private let join: @MainActor (Thing, Thing) -> Thing?
    private let send: @MainActor (Thing) async -> Bool

    init(join: @escaping @MainActor (Thing, Thing) -> Thing?, send: @escaping @MainActor (Thing) async -> Bool) {
        (self.join, self.send) = (join, send)
    }

    func add(_ thing: Thing) {
        if let last = waiting.last, let both = join(last, thing) {
            waiting[waiting.count - 1] = both
        } else {
            waiting.append(thing)
        }
        guard !sending else { return }
        sending = true
        Task {
            while !waiting.isEmpty { if await !send(waiting.removeFirst()) { waiting = [] } }
            sending = false
        }
    }
}
