import FeresaLink
import SwiftUI
import UIKit
import UserNotifications

@Observable final class Model {
    static let shared = Model()

    private(set) var home = HomeView(
        sessions: [], on: [:], devices: [], link: .unpaired, pcName: "", seenMs: nil, current: false, waiting: []
    )
    /// The devices that could not be reached and have not told of their sessions since.
    var off: Set<String> { Set(home.devices.filter(\.off).map(\.id)) }
    private(set) var paired = false { didSet { files.tellShare() } }
    private(set) var chats: [String: ChatPage] = [:]
    /// Answers on their way, by item.
    private(set) var answering: [String: Answer] = [:]
    /// Answers the PC has not confirmed; the library sends them again by itself.
    private(set) var unsent: Set<String> = []
    /// Why the PC would not take an answer, by item.
    private(set) var refusals: [String: String] = [:]
    /// Held commands that Claude was asked to read again, until their device says how that goes.
    private(set) var rereading: Set<String> = []
    /// Why one could not be read again, by item.
    private(set) var rereadTrouble: [String: String] = [:]
    /// Picked and typed but not sent yet, by item, so that leaving the page loses nothing.
    var drafts: [String: Draft] = [:]
    /// Written but not sent yet, by chat.
    var written: [String: Written] = Written.saved() { didSet { Written.save(written) } }
    /// Commands typed but not sent yet, by terminal.
    var commands: [String: String] = [:]
    var quietOrder = QuietOrder.saved() { didSet { if quietOrder != oldValue { quietOrder.save() } } }
    var startDraft = StartDraft.saved() { didSet { startDraft.save() } }
    /// The sessions the owner deletes, until no device lists them any more.
    var deleting: Set<String> = []
    /// What is asked or said of one of them, which waits until Home is in view.
    var removal: Removal?
    /// What a new session can start with on each device, as it last said.
    var startOptions: [String: StartOptions] = [:]
    /// The owner's messages a chat's page does not show yet, oldest first.
    var waiting: [String: [WaitingMessage]] = [:]
    /// Why the last thing asked of a chat did not work.
    var chatTrouble: [String: String] = [:]
    /// Queued messages handed over by Send now that their device does not show as the agent's yet, by chat.
    var sentNow: [String: Set<String>] = [:]
    /// Those of them that their device has yet to answer.
    @ObservationIgnored var pressedNow: Set<String> = []
    @ObservationIgnored var rewinds: [String: PutBack] = [:]
    /// The picture that is open large.
    var shownPicture: PictureLink?
    @ObservationIgnored let pictures = NSCache<NSString, UIImage>()
    let icons = ProjectIcons()
    /// Unpaired without any device knowing, so they still list this iPhone.
    var pcNotTold = false
    /// Why nothing works at all, in words for the owner.
    private(set) var trouble: String?
    var path: [Page] = [] {
        didSet {
            if path == oldValue { return }
            logLine("page", path.last?.name ?? "\(place)")
            if oldValue.isEmpty, place == .home { passedBy() }
        }
    }

    var place = Place.home {
        didSet {
            if place == oldValue { return }
            logLine("page", "\(place)")
            if oldValue == .home, path.isEmpty { passedBy() }
        }
    }
    /// Counts up for a place whose list is to go to its top.
    var toTop: [Place: Int] = [:]
    /// Where the owner is in a session, by its chat; the chat itself when nothing is here.
    var inside: [String: SessionPlace] = [:]
    /// The changed files of each session that is open, by its chat.
    var changed: [String: [ChangedFile]] = [:]
    /// What waits and was put off, or passed by on Home, so that it does not come up by itself any more.
    var later: Set<String> = []

    /// The terminals of the session that is looked at.
    var terminals: TerminalsView?
    /// Its web pages.
    var pages: PagesView?
    /// How the page that shows looks now.
    var pagePicture: PagePicture?
    @ObservationIgnored private var looking = false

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
            icons.homeChanged(home)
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
    func askToNotify() async {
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
        (rereading, rereadTrouble) = ([], [:])
        drafts = [:]
        written = [:]
        commands = [:]
        startDraft = StartDraft()
        quietOrder = QuietOrder()
        (deleting, removal) = ([], nil)
        startOptions = [:]
        waiting = [:]
        chatTrouble = [:]
        sentNow = [:]
        shownPicture = nil
        pictures.removeAllObjects()
        icons.forget()
        look(at: nil)
        path = []
        place = .home
        inside = [:]
        changed = [:]
        later = []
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
        forgetTaken(thread)
        chatTrouble[thread] = nil
        inside[thread] = nil
        changed[thread] = nil
    }

    private func shows(_ thread: String) -> Bool { path.contains { $0.isAbout(thread) } }

    /// `device` is what sent the owner here says of where the chat is, which Home may not know yet.
    func show(thread: String, item: String, on device: String? = nil, since date: Date = .now) {
        if let device { phone?.isOn(threadId: thread, device: device, atMs: Int64(date.timeIntervalSince1970 * 1000)) }
        let ask = home.sessions.flatMap(\.asks).first { $0.itemId == item }
        let page: Page = if let ask, ask.hasOwnPage { .ask(thread: thread, item: item) } else { .chat(thread: thread) }
        inside[thread] = nil
        if path.last != page { path = [page] }
    }

    func ask(thread: String, item: String) -> Ask? {
        for row in chats[thread]?.rows ?? [] {
            if case .ask(let ask) = row.body, ask.itemId == item { return ask }
        }
        return home.sessions.flatMap(\.asks).first { $0.itemId == item }
    }

    /// What Home showed as the owner went on to something else need not come up there again.
    private func passedBy() { if inFront { later.formUnion(waits.map(\.itemId)) } }

    // MARK: Terminals and web pages

    /// Has the PC tell live of a terminal or a web page, and with nil no more.
    func look(at look: Look?) {
        looking = look != nil
        #if DEBUG
        if demo != nil { return DemoLive.shared.look(at: look, self) }
        #endif
        phone?.look(at: look)
        if !looking { (terminals, pages, pagePicture) = (nil, nil, nil) }
    }

    // What was on its way as the owner left comes too late.
    fileprivate func terminalsChanged(_ new: TerminalsView) { if looking { terminals = new } }
    fileprivate func pagesChanged(_ new: PagesView) { if looking { pages = new } }
    fileprivate func pictureChanged(_ new: PagePicture?) { if looking { pagePicture = new } }

    // MARK: Answers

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
        await self.answer(ask.itemId, in: ask.threadId, answer)
    }

    /// A second press while the first is on its way gets what the first comes to.
    @discardableResult
    func answer(_ item: String, in thread: String, _ answer: Answer) async -> Outcome {
        guard let phone, paired else { return .refused(trouble ?? PhoneError.NotPaired.description) }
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

    /// Has a held command read again after that failed.
    func checkAgain(_ ask: Ask) async {
        guard let phone, paired, rereading.insert(ask.itemId).inserted else { return }
        rereadTrouble[ask.itemId] = nil
        do {
            try await phone.checkHeld(threadId: ask.threadId, itemId: ask.itemId)
            // That it is being read comes a moment after this, and Try again would flash up until then.
            try? await Task.sleep(for: .seconds(1))
        } catch {
            rereadTrouble[ask.itemId] = error.localizedDescription
        }
        rereading.remove(ask.itemId)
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
    var isShowingFiles: Bool { inFront && !lock.covers && isAt(.files) }

    /// Whether the owner can see this on screen now, as it is on the PC.
    func isShown(thread: String, item: String) -> Bool {
        guard inFront, !lock.covers, device(of: thread)?.current == true, sees(thread) || asking?.itemId == item else { return false }
        return home.sessions.contains { $0.asks.contains { $0.itemId == item } }
    }

    // MARK: What the library says

    /// Rows that move while another page covers Home would lie over each other when it goes.
    private var homeMoves: Animation? { path.isEmpty ? .glide : nil }

    fileprivate func homeChanged(_ new: HomeView) {
        let others = new.devices.map(\.id) != home.devices.map(\.id)
        withAnimation(homeMoves) { home = new }
        deleting.formIntersection(new.sessions.map(\.sessionId))
        icons.homeChanged(new)
        // Which of them can still be changed goes with the link.
        for thread in waiting.keys where shows(thread) { readWaiting(thread) }
        for thread in sentNow.keys where !isCurrent(thread) { forgetTaken(thread) }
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

    func add(_ row: Row, to thread: String) { chats[thread]?.rows.append(row) }

    /// With `answered`, what waits on a device that is off has an answer that has yet to go there.
    func show(_ demo: Demo, cards shown: Bool, answered: Bool = false) {
        self.demo = demo
        inFront = true
        waiting[demo.chat.threadId] = demo.waiting
        home = demo.home
        if answered { unsent = Set(home.sessions.filter(isOff).flatMap(\.asks).map(\.itemId)) }
        icons.showDemo(demo.home)
        paired = true
        chats[demo.chat.threadId] = demo.chat
        files.show(demo)
        guard shown else { return }
        for one in demo.cards { if let card = one.card { cards.show(card, of: one.device) } }
    }

    /// The demo's compaction is done: as from the PC, its line comes in before word that it is over, here long enough
    /// for a check to see both.
    func endCompaction(in thread: String) async {
        let rows = FeresaLink.demo(scene: "turns").chat.rows
        guard var page = chats[thread], var line = rows.first(where: {
            if case .notice(_, _, .compaction, _) = $0.body { true } else { false }
        }) else { return }
        line.atMs = Int64(Date.now.timeIntervalSince1970 * 1000)
        page.rows.append(line)
        chats[thread] = page
        try? await Task.sleep(for: .seconds(4))
        chats[thread]?.about?.compacting = nil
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
    func terminalsChanged(terminals: TerminalsView) { Task { @MainActor in Model.shared.terminalsChanged(terminals) } }
    func pagesChanged(pages: PagesView) { Task { @MainActor in Model.shared.pagesChanged(pages) } }
    func pictureChanged(picture: PagePicture?) { Task { @MainActor in Model.shared.pictureChanged(picture) } }
}

extension Error {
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
