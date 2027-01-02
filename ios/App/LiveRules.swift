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

nonisolated enum WaitedFor {
    static func words(what: String?, untilMs: Int64?, now: Date = .now) -> String {
        if let what { return "Waits for \(what)" }
        guard let untilMs else { return "Waits" }
        let until = Date(timeIntervalSince1970: Double(untilMs) / 1000), calendar = Calendar.current
        let time = until.formatted(date: .omitted, time: .shortened)
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: until)).day
        let day: String? = switch days {
        case 0: nil
        case 1: "tomorrow"
        case .some(2..<7): until.formatted(.dateTime.weekday(.wide))
        default: until.formatted(.dateTime.day().month(.abbreviated))
        }
        return "Waits until " + [day, time].compactMap(\.self).joined(separator: ", ")
    }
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

/// A date or time field of a page. It counts in days, weeks, months or milliseconds, from the start of 1970 or of the
/// day, as HTML does: by the Gregorian calendar and without a time zone.
nonisolated struct Moment {
    enum Kind { case date, time, dateTime, month, week }

    let kind: Kind
    private let lowest: Int?
    private let highest: Int?
    /// Nil when any value will do.
    private let step: Int?
    private let from: Int

    static let second = 1_000, minute = 60_000, day = 86_400_000

    init(_ kind: Kind, min: String? = nil, max: String? = nil, step: Double? = nil, from: String? = nil) {
        self.kind = kind
        (lowest, highest) = (min.flatMap { Self.read($0, kind) }, max.flatMap { Self.read($0, kind) })
        let unit = kind.isTimed ? Double(Self.second) : 1
        self.step = step.flatMap { $0 > 0 ? Int(exactly: ($0 * unit).rounded()) : nil }.map { Swift.max($0, 1) }
        self.from = from.flatMap { Self.read($0, kind) } ?? 0
    }

    func read(_ text: String) -> Int? { Self.read(text, kind) }

    /// Where the field starts: at its value, or else at now.
    func start(_ value: String, now: Date = .now, zone: TimeZone = .current) -> Int {
        if let at = read(value) { return fit(at) }
        let seconds = Int(now.timeIntervalSince1970.rounded(.down)) + zone.secondsFromGMT(for: now)
        let day = Self.floor(seconds, 86_400)
        let at = switch kind {
        case .date: day
        case .week: Self.floor(day + 3, 7)
        case .month: Self.months(day)
        case .time: Self.floor(seconds - day * 86_400, 60) * Self.minute
        case .dateTime: Self.floor(seconds, 60) * Self.minute
        }
        return fit(at)
    }

    func allows(_ at: Int) -> Bool {
        ranges.contains { $0.contains(at) } && (step == nil || (at - from) % step! == 0)
    }

    /// The nearest one that the field takes.
    func fit(_ at: Int) -> Int {
        if allows(at) { return at }
        let near = ranges.flatMap { range -> [Int] in
            let inside = Swift.min(Swift.max(at, range.lowerBound), range.upperBound)
            guard let step else { return [inside] }
            let below = from + Self.floor(inside - from, step) * step
            return [below, below + step].filter(range.contains)
        }
        return near.min { abs($0 - at) < abs($1 - at) } ?? Swift.min(Swift.max(at, ranges[0].lowerBound), ranges[0].upperBound)
    }

    var limits: ClosedRange<Int>? { ranges.count == 1 ? ranges[0] : nil }

    private var ranges: [ClosedRange<Int>] {
        let all = kind == .time ? 0...(Self.day - 1) : -25_000_000 * Self.day...100_000_000 * Self.day
        let (low, high) = (lowest ?? all.lowerBound, highest ?? all.upperBound)
        if low <= high { return [low...high] }
        // Over midnight. Any other field that says so takes nothing at all.
        return kind == .time ? [all.lowerBound...high, low...all.upperBound] : [low...low]
    }

    /// What every time that fits is a multiple of, in milliseconds.
    private var beat: Int {
        guard let step else { return Self.minute }
        var (a, b) = (step, abs(from))
        while b != 0 { (a, b) = (b, a % b) }
        return a
    }

    /// Between the minutes of a wheel that holds all that fit; iOS takes only parts of an hour.
    var minutes: Int {
        let beat = beat
        guard beat % Self.minute == 0 else { return 1 }
        return [30, 20, 15, 12, 10, 6, 5, 4, 3, 2].first { beat / Self.minute % $0 == 0 } ?? 1
    }

    /// Those to pick from, where whole minutes are not enough.
    func seconds(at: Int) -> [Int] {
        let whole = beat % Self.minute == 0 && (step != nil || at % Self.minute == 0)
        if whole { return [] }
        let every = step == nil ? 1 : [30, 20, 15, 12, 10, 6, 5, 4, 3, 2].first { beat % ($0 * Self.second) == 0 } ?? 1
        return Array(stride(from: 0, to: 60, by: every))
    }

    private static func read(_ text: String, _ kind: Kind) -> Int? {
        func parts(_ text: Substring, _ mark: Character, _ count: Int) -> [Int]? {
            let parts = text.split(separator: mark, omittingEmptySubsequences: false)
            guard parts.count == count, parts.allSatisfy({ !$0.isEmpty && $0.allSatisfy { ("0"..."9").contains($0) } }) else { return nil }
            let numbers = parts.compactMap { Int($0) }
            return numbers.count == count ? numbers : nil
        }
        func day(_ text: Substring) -> Int? {
            guard let p = parts(text, "-", 3), (1...9_999_999).contains(p[0]) else { return nil }
            let at = days(p[0], p[1], p[2])
            return (1...12).contains(p[1]) && civil(at) == (p[0], p[1], p[2]) ? at : nil
        }
        func time(_ text: Substring) -> Int? {
            let halves = text.split(separator: ".", omittingEmptySubsequences: false)
            guard let first = halves.first, halves.count <= 2, let p = parts(first, ":", 3) ?? parts(first, ":", 2) else { return nil }
            var rest = 0
            if halves.count == 2 {
                guard p.count == 3, (1...3).contains(halves[1].count), let part = parts(halves[1], ".", 1) else { return nil }
                rest = part[0] * [100, 10, 1][halves[1].count - 1]
            }
            let seconds = p.count == 3 ? p[2] : 0
            guard p[0] < 24, p[1] < 60, seconds < 60 else { return nil }
            return ((p[0] * 60 + p[1]) * 60 + seconds) * second + rest
        }
        switch kind {
        case .date: return day(text[...])
        case .time: return time(text[...])
        case .dateTime:
            let halves = text.split(omittingEmptySubsequences: false) { $0 == "T" || $0 == " " }
            guard halves.count == 2, let date = day(halves[0]), let time = time(halves[1]) else { return nil }
            return date * Self.day + time
        case .month:
            guard let p = parts(text[...], "-", 2), (1...9_999_999).contains(p[0]), (1...12).contains(p[1]) else { return nil }
            return (p[0] - 1970) * 12 + p[1] - 1
        case .week:
            let halves = text.components(separatedBy: "-W")
            guard halves.count == 2, let p = parts("\(halves[0])-\(halves[1])", "-", 2), (1...9_999_999).contains(p[0]) else { return nil }
            let at = week(p[0], p[1])
            return yearAndWeek(at) == (p[0], p[1]) ? at : nil
        }
    }

    func write(_ at: Int) -> String {
        func day(_ at: Int) -> String {
            let (y, m, d) = Self.civil(at)
            return "\(Self.digits(y, 4))-\(Self.digits(m))-\(Self.digits(d))"
        }
        func time(_ at: Int) -> String {
            let (seconds, rest) = (at / Self.second % 60, at % Self.second)
            let short = "\(Self.digits(at / Self.minute / 60)):\(Self.digits(at / Self.minute % 60))"
            if seconds == 0, rest == 0 { return short }
            return "\(short):\(Self.digits(seconds))" + (rest == 0 ? "" : ".\(Self.digits(rest, 3))")
        }
        switch kind {
        case .date: return day(at)
        case .time: return time(at)
        case .dateTime:
            let date = Self.floor(at, Self.day)
            return "\(day(date))T\(time(at - date * Self.day))"
        case .month:
            let year = Self.floor(at, 12)
            return "\(Self.digits(1970 + year, 4))-\(Self.digits(at - year * 12 + 1))"
        case .week:
            let (year, week) = Self.yearAndWeek(at)
            return "\(Self.digits(year, 4))-W\(Self.digits(week))"
        }
    }

    private static func digits(_ number: Int, _ least: Int = 2) -> String {
        let text = String(number)
        return String(repeating: "0", count: Swift.max(0, least - text.count)) + text
    }

    static func floor(_ a: Int, _ b: Int) -> Int { (a >= 0 ? a : a - b + 1) / b }

    /// Days since 1970-01-01, by years that begin in March, so that a leap day is their last.
    static func days(_ year: Int, _ month: Int, _ day: Int) -> Int {
        let y = month > 2 ? year : year - 1
        let era = floor(y, 400)
        let ofYear = (153 * (month + (month > 2 ? -3 : 9)) + 2) / 5 + day - 1
        let inEra = (y - era * 400) * 365 + (y - era * 400) / 4 - (y - era * 400) / 100 + ofYear
        return era * 146_097 + inEra - 719_468
    }

    static func civil(_ days: Int) -> (Int, Int, Int) {
        let at = days + 719_468
        let era = floor(at, 146_097)
        let inEra = at - era * 146_097
        let year = (inEra - inEra / 1_460 + inEra / 36_524 - inEra / 146_096) / 365
        let ofYear = inEra - (365 * year + year / 4 - year / 100)
        let month = (5 * ofYear + 2) / 153
        let real = month < 10 ? month + 3 : month - 9
        return (year + era * 400 + (real <= 2 ? 1 : 0), real, ofYear - (153 * month + 2) / 5 + 1)
    }

    private static func months(_ day: Int) -> Int {
        let (year, month, _) = civil(day)
        return (year - 1970) * 12 + month - 1
    }

    /// Weeks since 1970-W01, whose Thursday was the first day of 1970.
    static func week(_ year: Int, _ number: Int) -> Int { floor(days(year, 1, 4) + 3, 7) + number - 1 }

    /// A week is of the year its Thursday is in.
    static func yearAndWeek(_ at: Int) -> (Int, Int) {
        let year = civil(at * 7).0
        return (year, at - week(year, 1) + 1)
    }
}

private nonisolated extension Moment.Kind {
    var isTimed: Bool { self == .time || self == .dateTime }
}
