#if DEBUG
import FeresaLink
import SwiftUI

/// Long made-up chats that arrive as they do from a PC, for the check in `ios/Check/ChatCheck.swift`.
@Observable final class LateChats {
    enum Way: String, CaseIterable {
        /// A saved page shows until the PC's shorter one takes its place.
        case saved
        /// Nothing shows until the page comes.
        case late
        /// As `late`, with a reply that grows.
        case stream
        /// As `late`, ending in a reply much taller than the screen.
        case tall
        /// A saved page shows until the PC sends the same one, and that ends in such a reply too.
        case same
        /// As `saved`, with a reply that grows as often as the library tells of it.
        case busy
        /// As `late`, and the PC sends its page anew each time the app comes back to the front.
        case again
        /// As `late`, and only just too long for the room above the message box.
        case short
        /// As `saved`, ending in an answer the owner has not read, much taller than the screen.
        case new
        /// As `late`, with a message behind the turn under way. The PC takes a Send now of it, or refuses it at
        /// 150, or loses the agent right after at 600.
        case queued
    }

    static let total = 500
    static let page = 60
    static let waits = [0, 150, 600]
    static let olderWait = UserDefaults.standard.object(forKey: "OlderWait") as? String ?? "80"

    @ObservationIgnored private var stream: Task<Void, Never>?
    @ObservationIgnored private var changed: ((ChatPage) -> Void)?
    @ObservationIgnored private var timed: String?
    /// The chats whose agent has the queued message.
    @ObservationIgnored private var given: Set<String> = []

    static func home(read: Set<String> = []) -> HomeView {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let sessions = Way.allCases.flatMap { way in waits.map { (way, $0) } }.enumerated().map { at, chat in
            let id = "\(chat.0.rawValue)-\(chat.1)"
            return HomeSession(
                sessionId: id, threadId: id, title: id, project: "Lighthouse", icon: nil, group: .quiet,
                mark: read.contains(id) ? .idle : .finished, line: nil, asks: [], atMs: now - Int64(at) * 60_000,
                branch: nil, issues: [], pull: nil, plan: nil, movedTo: nil, epoch: nil, waits: nil, safeToRemove: false)
        }
        return HomeView(
            sessions: sessions, on: [:], devices: [], link: .connected(path: .sameNetwork), pcName: "Studio", seenMs: now, current: true,
            waiting: [])
    }

    /// Writes how long the main thread took from now until the page was on screen.
    private func time(_ what: String) {
        guard let file = UserDefaults.standard.string(forKey: "Times") else { return }
        let from = CACurrentMediaTime()
        Task {
            // The first frame after this one carries the change; the next says it is out.
            for _ in 0..<2 { await Frame.next() }
            let line = "\(what): \(Int((CACurrentMediaTime() - from) * 1000)) ms\n"
            guard let out = FileHandle(forWritingAtPath: file) else { return }
            _ = try? out.seekToEnd()
            try? out.write(contentsOf: Data(line.utf8))
            try? out.close()
        }
    }

    func saved(_ thread: String) -> ChatPage? {
        if timed != thread, [.saved, .same, .busy, .new].contains(parts(thread).way) {
            timed = thread
            time("a saved page")
        }
        return switch parts(thread).way {
        case .saved, .busy, .new: made(thread, 270..<470)
        case .same: made(thread, 300..<Self.total)
        case .late, .stream, .tall, .again, .short, .queued: nil
        }
    }

    func open(_ thread: String, changed: @escaping (ChatPage) -> Void) async -> ChatPage {
        let (way, wait) = parts(thread)
        if wait > 0 { try? await Task.sleep(for: .milliseconds(wait)) }
        var page = made(thread, (Self.total - Self.page)..<Self.total)
        if way == .short {
            page.rows = [Self.row(Self.total - 1, lines: 21)]
            page.firstItem = 0
        }
        if way == .new {
            page.rows[page.rows.count - 2].body = .you(
                text: "What is new?", pictures: 0, pictureIds: [], files: [], queued: false, given: false,
                worked: Worked(ms: 5_000, sinceMs: nil, outcome: .completed))
            page.read = ReadMark(toMs: Int64(Self.total - 2), after: [])
        }
        if way == .queued { page = withQueued(page, given: given.contains(thread)) }
        self.changed = changed
        time("the PC's page")
        stream?.cancel()
        if way == .again {
            stream = Task {
                let back = NotificationCenter.default.notifications(named: UIApplication.didBecomeActiveNotification)
                for await _ in back.map({ _ in }) {
                    try? await Task.sleep(for: .milliseconds(300))
                    if !Task.isCancelled { changed(page) }
                }
            }
        }
        if way == .stream || way == .busy {
            stream = Task {
                for lines in 2...400 {
                    try? await Task.sleep(for: .milliseconds(way == .busy ? 33 : 150))
                    if Task.isCancelled { return }
                    changed(made(thread, 0..<0, lines: lines))
                }
            }
        }
        return page
    }

    /// Slow to answer, so that what shows before it is the app's own doing.
    func sendNow(_ thread: String) async throws {
        try await Task.sleep(for: .seconds(4))
        let wait = parts(thread).wait
        if wait == 150 { throw PhoneError.Failed(message: "Claude is still starting. Try again in a moment.") }
        guard wait == 600 else {
            given.insert(thread)
            changed?(withQueued(made(thread, (Self.total - Self.page)..<Self.total), given: true))
            return
        }
        try await Task.sleep(for: .seconds(2))
        var page = withQueued(made(thread, (Self.total - Self.page)..<Self.total), given: false)
        changed?(page)
        page.about?.starting = true
        changed?(page)
    }

    private func withQueued(_ page: ChatPage, given: Bool) -> ChatPage {
        var page = page
        let text = "Also write a line for the changelog"
        page.rows.append(Row(
            id: "queued", atMs: Int64(Self.total), title: text,
            body: .you(text: text, pictures: 0, pictureIds: [], files: [], queued: true, given: given, worked: nil)))
        page.about = demo(scene: "working").chat.about
        return page
    }

    func close() {
        stream?.cancel()
        timed = nil
    }

    /// The page with its earlier rows, or with its last reply grown to `lines`.
    func older(_ page: ChatPage) async -> ChatPage {
        try? await Task.sleep(for: .milliseconds(Int(Self.olderWait) ?? 80))
        var page = page
        let first = Int(page.firstItem)
        let from = max(0, first - Self.page)
        page.rows = (from..<first).map { Self.row($0) } + page.rows
        page.firstItem = UInt32(from)
        return page
    }

    private func parts(_ thread: String) -> (way: Way, wait: Int) {
        let parts = thread.split(separator: "-")
        return (Way(rawValue: String(parts[0])) ?? .late, Int(parts[1]) ?? 0)
    }

    private func made(_ thread: String, _ rows: Range<Int>, lines: Int = 1) -> ChatPage {
        let way = parts(thread).way
        let streams = way == .stream || way == .busy
        let tall = way == .tall || way == .same || way == .new
        return ChatPage(
            threadId: thread, sessionId: thread, title: thread, project: "Lighthouse", mark: streams ? .running : .idle,
            firstItem: UInt32(rows.lowerBound),
            rows: rows.isEmpty ? [Self.row(Self.total - 1, lines: lines, streaming: true)]
                : rows.map { Self.row($0, lines: tall && $0 == Self.total - 1 ? 70 : lines, streaming: streams && $0 == Self.total - 1) },
            about: nil, read: nil)
    }

    private static func row(_ n: Int, lines: Int = 1, streaming: Bool = false) -> Row {
        let body: RowBody
        if n == total - 1 {
            let text = (1...lines).map { "Newest line \($0)" }.joined(separator: "\n\n")
            body = .reply(text: "The last reply.\n\n" + text, streaming: streaming, turn: nil)
        } else {
            switch n % 6 {
            case 0: body = .you(text: "Row \(n) asks for one more thing", pictures: UInt32(n % 4 == 0 ? 1 : 0), pictureIds: [], files: [], queued: false, given: false, worked: nil)
            case 1, 4: body = .reply(text: reply(n), streaming: false, turn: nil)
            case 2, 5:
                let steps = (0..<(n % 9 + 1)).map { Step(title: "Read file \($0).rs", detail: "src/file\($0).rs", state: .done, thought: false, kind: .read) }
                body = .steps(steps: steps)
            default: body = .notice(text: "Row \(n) is a notice", error: n % 4 == 0, kind: .other, compacted: nil)
            }
        }
        return Row(id: "row-\(n)", atMs: Int64(n), title: "Row \(n) in short", body: body)
    }

    private static func reply(_ n: Int) -> String {
        let long = "The queue keeps what was waiting, so a restart loses nothing and sends it in the order it was typed. "
        let paragraphs = (0..<(n % 5 + 1)).map { _ in String(repeating: long, count: n % 3 + 1) }
        let code = n % 4 == 1 ? ["```rust\nlet wait = Duration::from_secs(1 << tries);\nqueue.push_later(upload, wait);\n```"] : []
        let list = n % 7 < 3 ? ["- one\n- **two**\n- `three`", "## A heading"] : []
        return (["Row \(n) answers"] + paragraphs + code + list).joined(separator: "\n\n")
    }
}

/// Waits for the screen's next frame.
private final class Frame: NSObject {
    private var done: CheckedContinuation<Void, Never>?

    static func next() async {
        let frame = Frame()
        await withCheckedContinuation { done in
            frame.done = done
            CADisplayLink(target: frame, selector: #selector(tick)).add(to: .main, forMode: .common)
        }
    }

    @objc private func tick(_ link: CADisplayLink) {
        link.invalidate()
        done?.resume()
        done = nil
    }
}
#endif
