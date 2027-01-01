import FeresaLink
import SwiftUI

/// What is asked of a session's terminals and pages. Each answers why it did not work, in words for the owner.
extension Model {
    /// Looks at one of a session's places.
    func turn(to place: Look) {
        LiveLook.now = place
        // Another place's last content would show for a moment as if it were how it is now.
        if case .terminal = place { (pages, pagePicture) = (nil, nil) } else { terminals = nil }
        look(at: place)
    }

    /// Unless something else is looked at by now.
    func turnAway(from thread: String, terminals: Bool) {
        guard let now = LiveLook.now else { return }
        let same = switch now {
        case .terminal(let its, _): terminals && its == thread
        case .page(let its, _, _, _, _): !terminals && its == thread
        }
        guard same else { return }
        LiveLook.now = nil
        look(at: nil)
    }

    func startTerminal(in thread: String, cols: Int, rows: Int) async throws -> String {
        #if DEBUG
        if demo != nil { return DemoLive.shared.startTerminal(self) }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.startTerminal(threadId: thread, cols: UInt16(cols), rows: UInt16(rows))
    }

    func pass(_ data: String, to terminal: String, of thread: String) async -> String? {
        #if DEBUG
        if demo != nil { return DemoLive.shared.type(data, self) }
        #endif
        return await asked("terminal", "type") {
            try await $0.typeInTerminal(threadId: thread, terminalId: terminal, data: data)
        }
    }

    func endTerminal(_ terminal: String, of thread: String) async -> String? {
        #if DEBUG
        if demo != nil { return DemoLive.shared.endTerminal(terminal, self) }
        #endif
        return await asked("terminal", "end") { try await $0.endTerminal(threadId: thread, terminalId: terminal) }
    }

    /// To the Browser with this page in front.
    func browse(_ url: String, in thread: String) {
        LiveLook.toOpen[thread] = url
        withAnimation(.glide) { inside[thread] = .browser }
    }

    func openPage(_ url: String, in thread: String) async throws -> String {
        #if DEBUG
        if demo != nil { return DemoLive.shared.openPage(url, self) }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.openPage(threadId: thread, url: url)
    }

    func use(_ page: String, of thread: String, _ act: PageAct) async -> String? {
        #if DEBUG
        if demo != nil { return await DemoLive.shared.use(page, act, self) }
        #endif
        return await asked("page", "use") { try await $0.usePage(threadId: thread, pageId: page, act: act) }
    }

    /// Gives this copy to the page that shows, and deletes it here; answers the id for the answer.
    /// For one of a folder, `folder` is the id that all its files share, and `folders` those it lies in.
    func givePageFile(_ item: Shares.Item, in thread: String, folder: String? = nil, folders: [String] = []) async throws -> String {
        defer { Files.discard([item]) }
        #if DEBUG
        if demo != nil { return DemoLive.shared.givePageFile((folders + [item.name]).joined(separator: "/")) }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.givePageFile(threadId: thread, path: Files.path(of: item), name: item.name, folder: folder, folders: folders)
    }

    private func asked(_ part: String, _ what: String, _ call: (Phone) async throws -> Void) async -> String? {
        guard let phone else { return PhoneError.NotPaired.localizedDescription }
        do {
            try await call(phone)
            return nil
        } catch {
            logLine(part, "could not \(what): \(error.kind)", .warn)
            return error.localizedDescription
        }
    }
}

enum LiveLook {
    fileprivate static var now: Look?
    /// The pages a session's terminals serve, by its chat, and the one to open next.
    static var served: [String: [String]] = [:]
    static var toOpen: [String: String] = [:]
}

/// A line that says what is wrong with what is shown.
struct LiveNote: View {
    let words: String

    var body: some View {
        Text(words)
            .type(14)
            .foregroundStyle(Color.text2)
            .multilineTextAlignment(.center)
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
            .background(Color.raised, in: .rect(cornerRadius: 16, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.hair) }
            .padding(.horizontal, 20)
    }
}

/// Nothing is there yet, and what to do about it.
struct LiveEmpty<Below: View>: View {
    let icon: IconName
    let title: String
    let words: String
    @ViewBuilder let below: Below

    var body: some View {
        VStack(spacing: 0) {
            Icon(icon, size: 30)
                .foregroundStyle(Color.text2)
                .frame(width: 72, height: 72)
                .background(Color.surface, in: .circle)
                .overlay { Circle().strokeBorder(Color.hair) }
            Text(title).type(20, .semibold).foregroundStyle(Color.text1).padding(.top, 18)
            Text(words).type(16).foregroundStyle(Color.text2).multilineTextAlignment(.center).padding(.top, 6)
            below.padding(.top, 22)
        }
        .padding(.horizontal, 36)
        .frame(maxWidth: 420)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
