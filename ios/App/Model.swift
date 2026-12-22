import FeresaLink
import SwiftUI
import UIKit
import UserNotifications

/// Where a tap leads.
enum Page: Hashable {
    case chat(thread: String)
    /// A question or a plan on a page of its own.
    case ask(thread: String, item: String)
    case settings
}

@Observable final class Model {
    static let shared = Model()

    private(set) var home = HomeView(sessions: [], link: .unpaired, pcName: "", seenMs: nil)
    private(set) var paired = false
    private(set) var chats: [String: ChatPage] = [:]
    /// Answers on their way, by item.
    private(set) var answering: [String: Answer] = [:]
    /// Answers the PC has not confirmed; the library sends them again by itself.
    private(set) var unsent: Set<String> = []
    /// Why nothing works at all, in words for the owner.
    private(set) var trouble: String?
    var path: [Page] = []

    let cards = Cards()
    @ObservationIgnored private var phone: Phone?
    @ObservationIgnored private var inFront = false

    var away: Bool { home.link == .away }

    /// Also runs when iOS wakes the app in the background, so it only gets ready and goes online for nothing.
    func start() {
        guard phone == nil else { return }
        do {
            let dir = try FileManager.default.url(
                for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
            ).appendingPathComponent("Feresa")
            try FileManager.default.createDirectory(
                at: dir, withIntermediateDirectories: true,
                attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
            let phone = try Phone(
                dir: dir.path, key: key("link"), pushKey: key("push"), app: AppInfo.this, listener: Ears())
            Secrets.shareWithCard()
            self.phone = phone
            trouble = nil
            home = phone.home()
            paired = phone.isPaired()
            readUnsent()
        } catch {
            trouble = error.localizedDescription
        }
    }

    private func key(_ name: String) throws -> Data {
        if let key = Secrets.read(name) { return key }
        guard Secrets.isMissing(name) else { throw Locked() }
        let key = newKey()
        try Secrets.write(name, key)
        return key
    }

    private struct Locked: LocalizedError {
        var errorDescription: String? { "Unlock your iPhone once, then open Feresa again." }
    }

    func cameToFront() async {
        inFront = true
        start()
        guard paired, let phone else { return }
        cards.cameToFront()
        await phone.connect()
    }

    func leftFront() {
        inFront = false
        guard answering.isEmpty else { return }
        phone?.rest()
    }

    // MARK: Pairing

    func pair(_ code: String) async throws -> String {
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.pair(code: code, name: UIDevice.current.name)
    }

    /// After the two stars have joined, so the pairing page is not pulled away under them.
    func finishPairing() async {
        paired = true
        await cameToFront()
        let center = UNUserNotificationCenter.current()
        _ = try? await center.requestAuthorization(options: [.alert, .sound])
        UIApplication.shared.registerForRemoteNotifications()
        await sendPush()
    }

    func unpair() async {
        await phone?.unpair()
        forget()
    }

    private func forget() {
        paired = false
        path = []
        chats = [:]
        answering = [:]
        unsent = []
        cards.endAll()
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    }

    // MARK: Chats

    func chat(_ thread: String) -> ChatPage? { chats[thread] ?? phone?.savedChat(threadId: thread) }

    /// Nil once it is open, or why it is not.
    func open(_ thread: String) async -> String? {
        guard let phone else { return nil }
        do {
            chats[thread] = try await phone.openChat(threadId: thread)
            return nil
        } catch PhoneError.OutOfReach {
            // The library opens it when the PC is back, and the page says so by itself.
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    func older(_ thread: String) async {
        if let page = try? await phone?.older(threadId: thread) { chats[thread] = page }
    }

    func close(_ thread: String) {
        // The question page and the chat under it are the same chat.
        let stillShown = path.contains { page in
            switch page {
            case .chat(let open), .ask(let open, _): open == thread
            case .settings: false
            }
        }
        if stillShown { return }
        phone?.closeChat(threadId: thread)
        chats[thread] = nil
    }

    func show(thread: String, item: String) {
        let ask = home.sessions.flatMap(\.asks).first { $0.itemId == item }
        let page: Page = if let ask, ask.hasOwnPage { .ask(thread: thread, item: item) } else { .chat(thread: thread) }
        if path.last != page { path = [page] }
    }

    func ask(thread: String, item: String) -> Ask? {
        for row in chats[thread]?.rows ?? [] {
            if case .ask(let ask) = row.body, ask.itemId == item { return ask }
        }
        return home.sessions.flatMap(\.asks).first { $0.itemId == item }
    }

    // MARK: Answers

    @discardableResult
    func answer(_ ask: Ask, _ answer: Answer) async -> Answered? {
        await self.answer(thread: ask.threadId, item: ask.itemId, answer)
    }

    /// Nil when the PC has not confirmed it in time; it is kept and sent again.
    func answer(thread: String, item: String, _ answer: Answer) async -> Answered? {
        start()
        guard let phone, answering[item] == nil else { return nil }
        // iOS would otherwise pause the app halfway through.
        let time = UIApplication.shared.beginBackgroundTask()
        defer { UIApplication.shared.endBackgroundTask(time) }
        answering[item] = answer
        var answered: Answered?
        do {
            answered = try await phone.answer(threadId: thread, itemId: item, answer: answer, withinMs: 15_000)
        } catch {}
        withAnimation(.glide) {
            answering[item] = nil
            readUnsent()
        }
        if !inFront, answering.isEmpty { phone.rest() }
        return answered
    }

    private func readUnsent() {
        unsent = Set(phone?.unsent().map(\.itemId) ?? []).subtracting(answering.keys)
    }

    // MARK: Being told

    func sendPush() async {
        guard paired, let phone else { return }
        try? await phone.setPush(push: await cards.setup())
    }

    var card: Card? { phone?.card() }
    var isInFront: Bool { inFront }

    // MARK: What the library says

    fileprivate func homeChanged(_ new: HomeView) {
        withAnimation(.glide) { home = new }
        readUnsent()
        cards.homeChanged()
        clearAnswered()
    }

    fileprivate func chatChanged(_ page: ChatPage) {
        if chats[page.threadId] != nil { chats[page.threadId] = page }
    }

    fileprivate func chatGone(_ thread: String) {
        chats[thread] = nil
        path.removeAll { page in
            switch page {
            case .chat(let open), .ask(let open, _): open == thread
            case .settings: false
            }
        }
    }

    fileprivate func linkChanged(_ link: LinkState) {
        withAnimation(.glide) { home.link = link }
        if link == .unpaired, paired { forget() }
    }

    /// A notification about something answered since has nothing left to say.
    private func clearAnswered() {
        guard case .connected = home.link else { return }
        let waiting = Set(home.sessions.flatMap(\.asks).filter { $0.state == .pending }.map(\.itemId))
        Task {
            let center = UNUserNotificationCenter.current()
            let done = await center.deliveredNotifications().filter {
                ($0.request.content.userInfo["item"] as? String).map { !waiting.contains($0) } ?? false
            }
            center.removeDeliveredNotifications(withIdentifiers: done.map(\.request.identifier))
        }
    }

    #if DEBUG
    func show(_ demo: Demo, card: Bool) {
        home = demo.home
        paired = true
        chats[demo.chat.threadId] = demo.chat
        if card, let made = demo.card { cards.show(made) }
    }
    #endif
}

/// The library calls from its own threads.
private nonisolated final class Ears: Listener {
    func homeChanged(home: HomeView) { Task { @MainActor in Model.shared.homeChanged(home) } }
    func chatChanged(page: ChatPage) { Task { @MainActor in Model.shared.chatChanged(page) } }
    func chatGone(threadId: String) { Task { @MainActor in Model.shared.chatGone(threadId) } }
    func linkChanged(link: LinkState) { Task { @MainActor in Model.shared.linkChanged(link) } }
}

extension PhoneError: @retroactive LocalizedError {
    public var errorDescription: String? { description }
}

extension Ask {
    var hasOwnPage: Bool {
        switch kind {
        case .question, .plan: true
        case .permission, .unknown: false
        }
    }
}

extension AppInfo {
    static var this: AppInfo {
        let bundle = Bundle.main
        return AppInfo(
            bundleId: bundle.bundleIdentifier ?? "", teamId: team, apple: isTestBuild ? .test : .live,
            version: bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
    }

    /// The keychain names every item's group, which starts with the team the app was signed by.
    private static var team: String {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "feresa",
            kSecAttrAccount as String: "link", kSecReturnAttributes as String: true,
        ]
        var out: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess,
              let group = (out as? [String: Any])?[kSecAttrAccessGroup as String] as? String else { return "" }
        return String(group.prefix { $0 != "." })
    }

    /// Only a build put on the phone from a Mac carries a profile, and that one says which service it may use.
    private static var isTestBuild: Bool {
        guard let url = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
              let data = try? Data(contentsOf: url) else { return false }
        let text = String(decoding: data, as: UTF8.self)
        guard let at = text.range(of: "<key>aps-environment</key>") else { return false }
        return text[at.upperBound...].prefix(60).contains("development")
    }
}
