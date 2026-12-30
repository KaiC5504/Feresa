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
    case newSession
    case files

    func isAbout(_ thread: String) -> Bool {
        switch self {
        case .chat(let shown), .ask(let shown, _): shown == thread
        case .settings, .newSession, .files: false
        }
    }

    /// For the log.
    var name: String {
        switch self {
        case .chat(let thread): "chat \(thread)"
        case .ask(let thread, let item): "ask \(item) of \(thread)"
        case .settings: "settings"
        case .newSession: "new session"
        case .files: "files"
        }
    }
}

@Observable final class Model {
    static let shared = Model()

    private(set) var home = HomeView(
        sessions: [], on: [:], devices: [], link: .unpaired, pcName: "", seenMs: nil, current: false, waiting: [])
    private(set) var paired = false { didSet { files.tellShare() } }
    private(set) var chats: [String: ChatPage] = [:]
    /// Answers on their way, by item.
    private(set) var answering: [String: Answer] = [:]
    /// Answers the PC has not confirmed; the library sends them again by itself.
    private(set) var unsent: Set<String> = []
    /// Why the PC would not take an answer, by item.
    private(set) var refusals: [String: String] = [:]
    /// Picked and typed but not sent yet, by item, so that leaving the page loses nothing.
    var drafts: [String: Draft] = [:]
    /// Written but not sent yet, by chat.
    var written: [String: Written] = Written.saved() { didSet { Written.save(written) } }
    var startDraft = StartDraft.saved() { didSet { startDraft.save() } }
    /// What a new session can start with on each device, as it last said.
    var startOptions: [String: StartOptions] = [:]
    /// The owner's messages a chat's page does not show yet, oldest first.
    var waiting: [String: [WaitingMessage]] = [:]
    /// Why the last thing asked of a chat did not work.
    var chatTrouble: [String: String] = [:]
    /// Queued messages the agent was handed by Send now and has yet to read, by chat.
    var sentNow: [String: Set<String>] = [:]
    @ObservationIgnored var rewinds: [String: PutBack] = [:]
    /// The picture that is open large.
    var shownPicture: PictureLink?
    @ObservationIgnored let pictures = NSCache<NSString, UIImage>()
    /// Unpaired without any device knowing, so they still list this iPhone.
    var pcNotTold = false
    /// Why nothing works at all, in words for the owner.
    private(set) var trouble: String?
    var path: [Page] = [] {
        didSet { if path != oldValue { logLine("page", path.last?.name ?? "home") } }
    }

    let cards = Cards()
    let files = Files()
    let lock = Lock()
    @ObservationIgnored private var going: [String: Task<Outcome, Never>] = [:]
    @ObservationIgnored private(set) var phone: Phone?
    @ObservationIgnored private var inFront = false

    /// No device can be reached.
    var away: Bool { home.link == .away }
    /// Known to have no PC, unlike an app that could not read its keys yet.
    var isUnpaired: Bool { phone != nil && !paired }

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
            Log.shared.keep(in: phone)
            files.start(phone)
        } catch {
            trouble = error.localizedDescription
            logLine("app", "cannot start: \(type(of: error))", .error)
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
        Log.shared.cameToFront(true)
        start()
        Log.shared.takeFromExtensions()
        guard paired, let phone else { return }
        cards.cameToFront()
        files.cameToFront()
        await phone.connect()
        await askToNotify()
    }

    func leftFront() {
        inFront = false
        Log.shared.cameToFront(false)
        guard let phone else { return }
        phone.rest()
        let time = UIApplication.shared.beginBackgroundTask()
        Task {
            await phone.finishLog()
            UIApplication.shared.endBackgroundTask(time)
        }
    }

    // MARK: Pairing

    func pair(_ code: String) async throws -> String {
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.pair(code: code, name: UIDevice.current.name)
    }

    /// After the two stars have joined, so the pairing page is not pulled away under them.
    func finishPairing() async {
        paired = true
        UIApplication.shared.registerForRemoteNotifications()
        await cameToFront()
    }

    /// iOS asks once; when that was missed at pairing, the next launch asks.
    private func askToNotify() async {
        let center = UNUserNotificationCenter.current()
        guard await center.notificationSettings().authorizationStatus == .notDetermined else { return }
        _ = try? await center.requestAuthorization(options: [.alert, .sound])
        await sendPush()
    }

    func unpair() async {
        guard let phone else { return }
        let told = await phone.unpair()
        forget()
        pcNotTold = !told
    }

    /// A new push key too: a PC that was not told goes on sending, and this phone must no longer be able to read it.
    /// The link key stays, as it is what a PC knows this iPhone by: with another it would be listed a second time.
    private func forget() {
        guard paired else { return }
        paired = false
        UIApplication.shared.unregisterForRemoteNotifications()
        Secrets.remove("push")
        Secrets.stopSharingWithCard()
        refusals = [:]
        drafts = [:]
        written = [:]
        startDraft = StartDraft()
        startOptions = [:]
        waiting = [:]
        chatTrouble = [:]
        sentNow = [:]
        shownPicture = nil
        pictures.removeAllObjects()
        path = []
        chats = [:]
        answering = [:]
        unsent = []
        cards.forget()
        files.forget()
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        phone = nil
        Log.shared.keep(in: nil)
        start()
    }

    // MARK: Chats

    func chat(_ thread: String) -> ChatPage? {
        #if DEBUG
        if let lateChats { return chats[thread] ?? lateChats.saved(thread) }
        #endif
        return chats[thread] ?? phone?.savedChat(threadId: thread)
    }

    /// Nil once it is open, or why it is not.
    func open(_ thread: String) async -> String? {
        #if DEBUG
        if let lateChats { return await open(thread, in: lateChats) }
        #endif
        guard let phone else { return nil }
        readWaiting(thread)
        do {
            take(try await phone.openChat(threadId: thread))
            return nil
        } catch PhoneError.OutOfReach {
            // The library opens it when the PC is back, and the page says so by itself.
            return nil
        } catch {
            logLine("chat", "could not open \(thread): \(error.kind)", .warn)
            return error.localizedDescription
        }
    }

    func older(_ thread: String) async {
        #if DEBUG
        if let lateChats {
            guard let page = chats[thread] else { return }
            let more = await lateChats.older(page)
            if let now = chats[thread], now.firstItem == page.firstItem {
                let last = now.rows.suffix(1)
                chats[thread] = ChatPage(
                    threadId: more.threadId, sessionId: more.sessionId, title: more.title, project: more.project,
                    mark: more.mark, firstItem: more.firstItem, rows: more.rows.dropLast() + last, about: nil, read: nil)
            }
            return
        }
        #endif
        if let page = try? await phone?.older(threadId: thread) { chats[thread] = page }
    }

    func close(_ thread: String) {
        // The question page and the chat over it are the same chat.
        if shows(thread) { return }
        #if DEBUG
        lateChats?.close()
        #endif
        phone?.closeChat(threadId: thread)
        chats[thread] = nil
        chatTrouble[thread] = nil
    }

    private func shows(_ thread: String) -> Bool { path.contains { $0.isAbout(thread) } }

    /// `device` is what sent the owner here says of where the chat is, which Home may not know yet.
    func show(thread: String, item: String, on device: String? = nil) {
        if let device { phone?.isOn(threadId: thread, device: device) }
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

    private static let finalNote = "final-"

    enum Outcome {
        case answered(Answered)
        /// Not confirmed in time; the library sends it again by itself.
        case kept
        case refused(String)
    }

    struct Draft {
        var picked: [Int: [String]] = [:]
        var typed: [Int: String] = [:]
        var feedback = ""
        /// The question that shows, of several.
        var at = 0
    }

    @discardableResult
    func answer(_ ask: Ask, _ answer: Answer) async -> Outcome {
        await self.answer(thread: ask.threadId, item: ask.itemId, answer)
    }

    /// A second press while the first is on its way gets what the first comes to.
    func answer(thread: String, item: String, on device: String? = nil, _ answer: Answer) async -> Outcome {
        start()
        guard let phone, paired else { return .refused(trouble ?? PhoneError.NotPaired.description) }
        if let device {
            // Unpaired while it was off, it goes on asking until it hears of that.
            guard phone.devices().contains(where: { $0.id == device }) else {
                return .refused("That device is no longer paired. Remove this iPhone in Feresa there too.")
            }
            phone.isOn(threadId: thread, device: device)
        }
        if let first = going[item] { return await first.value }
        let sending = Task { await send(phone, thread, item, answer) }
        going[item] = sending
        return await sending.value
    }

    private func send(_ phone: Phone, _ thread: String, _ item: String, _ answer: Answer) async -> Outcome {
        // iOS would otherwise pause the app halfway through.
        let time = UIApplication.shared.beginBackgroundTask()
        defer { UIApplication.shared.endBackgroundTask(time) }
        answering[item] = answer
        refusals[item] = nil
        let outcome: Outcome
        do {
            outcome = .answered(try await phone.answer(threadId: thread, itemId: item, answer: answer, withinMs: 15_000))
            drafts[item] = nil
            feel()
        } catch PhoneError.OutOfReach {
            outcome = .kept
        } catch {
            outcome = .refused(error.localizedDescription)
        }
        going[item] = nil
        withAnimation(.glide) {
            answering[item] = nil
            if case .refused(let why) = outcome { refusals[item] = why }
            readUnsent()
        }
        return outcome
    }

    /// How an answer to this stands, as the card says it; nil when none is under way.
    func cardAnswer(_ item: String) -> CardAnswer? {
        if let answer = answering[item] { return answer == .deny ? .denying : .allowing }
        return unsent.contains(item) || refusals[item] != nil ? .unsent : nil
    }

    private func readUnsent() {
        unsent = Set(phone?.unsent().map(\.itemId) ?? []).subtracting(answering.keys)
    }

    // MARK: Being told

    func sendPush() async {
        guard paired, let phone else { return }
        Log.shared.takeFromExtensions()
        let setup = await cards.setup()
        do {
            try await phone.setPush(push: setup, cards: cards.tokens(phone.devices().first?.id))
        } catch {
            logLine("push", "setup not sent yet: \(error.kind)", .warn)
        }
    }

    var isInFront: Bool { inFront }
    var isShowingFiles: Bool { inFront && !lock.covers && path.last == .files }

    /// Whether the owner can see this on screen now, as it is on the PC.
    func isShown(thread: String, item: String) -> Bool {
        guard inFront, !lock.covers, device(of: thread)?.current == true, path.last?.isAbout(thread) ?? true else { return false }
        return home.sessions.contains { $0.asks.contains { $0.itemId == item } }
    }

    // MARK: What the library says

    /// Rows that move while another page covers Home would lie over each other when it goes.
    private var homeMoves: Animation? { path.isEmpty ? .glide : nil }

    fileprivate func homeChanged(_ new: HomeView) {
        let others = new.devices.map(\.id) != home.devices.map(\.id)
        withAnimation(homeMoves) { home = new }
        // Which of them can still be changed goes with the link.
        for thread in waiting.keys where shows(thread) { readWaiting(thread) }
        readUnsent()
        Log.shared.takeFromExtensions()
        cards.homeChanged()
        clearAnswered()
        files.tellShare()
        if others { Task { await sendPush() } }
    }

    private func take(_ page: ChatPage) {
        settleSentNow(page, after: chats[page.threadId])
        chats[page.threadId] = page
    }

    fileprivate func chatChanged(_ page: ChatPage) {
        guard shows(page.threadId) else { return }
        take(page)
        settleRewind(page)
        readWaiting(page.threadId)
    }

    fileprivate func chatGone(_ thread: String) {
        chats[thread] = nil
        sentNow[thread] = nil
        path.removeAll { $0.isAbout(thread) }
    }

    fileprivate func linkChanged(_ link: LinkState) {
        withAnimation(homeMoves) { home.link = link }
        if link == .unpaired, paired { forget() }
    }

    fileprivate func answerRefused(_ thread: String, _ item: String, _ why: String) {
        withAnimation(.glide) {
            refusals[item] = why
            readUnsent()
        }
        if !inFront { Task { await note("\(pc(of: thread).leading) did not take your answer", why, thread: thread, item: item) } }
    }

    fileprivate func messageRefused(_ thread: String, _ error: PhoneError) {
        readWaiting(thread)
        if let start = waiting[thread]?.first(where: { $0.starts && $0.refused != nil }) {
            let why = start.refused ?? error.localizedDescription
            if inFront, path.last?.isAbout(thread) == true { return takeBack(start, in: thread) }
            Task { await note("\(pc(of: thread).leading) could not start the session", why, thread: thread, item: thread) }
        } else if error == .NotFound {
            // With its chat gone, there is nowhere else to read it.
            for message in waiting[thread] ?? [] where message.refused != nil {
                discard(message, in: thread)
                Task {
                    await note(
                        "That chat is gone, so this was not sent", message.text.isEmpty ? "Pictures" : message.text, thread: thread, item: message.sendId)
                }
            }
        } else if !inFront || path.last?.isAbout(thread) != true {
            let why = error.localizedDescription
            Task { await note("\(pc(of: thread).leading) did not take your message", why, thread: thread, item: thread) }
        }
    }

    /// A notification of the app's own, about an answer or a message. One that is `final` stays when its item no longer waits.
    func note(_ title: String, _ body: String, thread: String, item: String, final: Bool = true) async {
        let note = UNMutableNotificationContent()
        note.title = title
        note.body = body
        note.userInfo = ["thread": thread, "item": item]
        if let device = device(of: thread) { note.userInfo["device"] = device.id }
        try? await UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: (final ? Self.finalNote : "unsent-") + item, content: note, trigger: nil))
    }

    /// A notification about something answered since has nothing left to say.
    private func clearAnswered() {
        let current = Set(home.devices.filter(\.current).map(\.id))
        guard !current.isEmpty else { return }
        let first = home.devices.first?.id
        let waiting = Set(home.sessions.flatMap(\.asks).filter { $0.state == .pending }.map(\.itemId))
        Task {
            let center = UNUserNotificationCenter.current()
            let done = await center.deliveredNotifications().filter {
                let info = $0.request.content.userInfo
                guard !$0.request.identifier.hasPrefix(Self.finalNote), let item = info["item"] as? String,
                    let device = info["device"] as? String ?? first, current.contains(device)
                else { return false }
                return !waiting.contains(item)
            }
            center.removeDeliveredNotifications(withIdentifiers: done.map(\.request.identifier))
        }
    }

    #if DEBUG
    @ObservationIgnored private(set) var demo: Demo?
    @ObservationIgnored private(set) var lateChats: LateChats?

    func showLateChats() {
        lateChats = LateChats()
        home = LateChats.home()
        paired = true
    }

    private func open(_ thread: String, in late: LateChats) async -> String? {
        let page = await late.open(thread) { grown in
            guard self.shows(thread), var page = self.chats[thread], let last = grown.rows.last else { return }
            if grown.rows.count > 1 { return self.chatChanged(grown) }
            page.rows[page.rows.count - 1] = last
            self.chatChanged(page)
        }
        take(page)
        // The PC has the chat read by now and says so, which Home takes in with an animation.
        homeChanged(LateChats.home(read: [thread]))
        return nil
    }

    func show(_ demo: Demo, cards shown: Bool) {
        self.demo = demo
        inFront = true
        waiting[demo.chat.threadId] = demo.waiting
        home = demo.home
        paired = true
        chats[demo.chat.threadId] = demo.chat
        files.show(demo)
        guard shown else { return }
        for one in demo.cards { if let card = one.card { cards.show(card, of: one.device) } }
    }
    #endif
}

/// The library calls from its own threads.
private nonisolated final class Ears: Listener {
    func homeChanged(home: HomeView) { Task { @MainActor in Model.shared.homeChanged(home) } }
    func chatChanged(page: ChatPage) { Task { @MainActor in Model.shared.chatChanged(page) } }
    func chatGone(threadId: String) { Task { @MainActor in Model.shared.chatGone(threadId) } }
    func linkChanged(link: LinkState) { Task { @MainActor in Model.shared.linkChanged(link) } }
    func answerRefused(threadId: String, itemId: String, error: PhoneError) {
        Task { @MainActor in Model.shared.answerRefused(threadId, itemId, error.localizedDescription) }
    }
    func messageRefused(threadId: String, error: PhoneError) {
        Task { @MainActor in Model.shared.messageRefused(threadId, error) }
    }
    func transfersChanged(transfers: [Transfer]) { Task { @MainActor in Model.shared.files.changed(transfers) } }
}

private extension Error {
    /// The case alone, for the log: a message can quote anything.
    var kind: String {
        guard let error = self as? PhoneError else { return "\(type(of: self))" }
        if case .Failed = error { return "Failed" }
        return "\(error)"
    }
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
