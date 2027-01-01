import ActivityKit
import FeresaLink
import UIKit
import UserNotifications

/// The Live card from the app's side, and the tokens the PC needs to reach this phone.
@Observable final class Cards {
    var notify = Cards.read("notify", true) { didSet { save("notify", notify) } }
    var sound = Cards.read("sound", true) { didSet { save("sound", sound) } }
    var showCard = Cards.read("showCard", true) {
        didSet {
            save("showCard", showCard)
            if showCard { homeChanged() } else { endAll() }
        }
    }
    /// What the owner chose in iOS, which the switches cannot change; nil until iOS has said.
    private(set) var leave: NotifyLeave?
    var notificationsAllowed: Bool { leave != .denied }

    // Kept over a restart: iOS hands tokens over some seconds after a launch, and telling the PC there are none
    // until then would make it start a second card.
    @ObservationIgnored private var deviceToken = UserDefaults.standard.string(forKey: "deviceToken") {
        didSet { UserDefaults.standard.set(deviceToken, forKey: "deviceToken") }
    }
    @ObservationIgnored private var startToken = UserDefaults.standard.string(forKey: "startToken") {
        didSet { UserDefaults.standard.set(startToken, forKey: "startToken") }
    }
    /// Of the live cards, by their id.
    @ObservationIgnored private var cardTokens = Cards.savedCards() {
        didSet { UserDefaults.standard.set(try? JSONEncoder().encode(cardTokens), forKey: "cards") }
    }
    @ObservationIgnored private var watched = Set<String>()
    /// What the card of each device shows.
    @ObservationIgnored private var shown: [String: Card] = [:]

    private struct Token: Codable {
        /// Nil from a device that does not say which one it is.
        var device: String?
        var token: String
        var startedMs: Int64
    }

    private static func read(_ name: String, _ fallback: Bool) -> Bool {
        UserDefaults.standard.object(forKey: name) as? Bool ?? fallback
    }

    private static func savedCards() -> [String: Token] {
        let live = Set(Activity<FeresaCard>.activities.filter(\.isLive).map(\.attributes.id))
        let saved = UserDefaults.standard.data(forKey: "cards")
        return (saved.flatMap { try? JSONDecoder().decode([String: Token].self, from: $0) } ?? [:])
            .filter { live.contains($0.key) }
    }

    private func save(_ name: String, _ on: Bool) {
        UserDefaults.standard.set(on, forKey: name)
        logLine("app", "\(name) switched: \(on)")
        Task { await Model.shared.sendPush() }
    }

    /// From launch, whether or not anything is on screen: iOS wakes the app just to hand over a token.
    func watch() {
        Task {
            for await token in Activity<FeresaCard>.pushToStartTokenUpdates {
                startToken = token.hex
                logLine("card", "iOS gave the token that starts cards")
                await Model.shared.sendPush()
            }
        }
        Task {
            // A card a push started can exist before this runs, and activityUpdates may not repeat it.
            for activity in Activity<FeresaCard>.activities { watch(activity) }
            for await activity in Activity<FeresaCard>.activityUpdates { watch(activity) }
        }
    }

    private func watch(_ activity: Activity<FeresaCard>) {
        // One a PC started that has not heard yet of the unpairing or of the switch.
        if Model.shared.isUnpaired || !showCard { return end([activity.id]) }
        guard watched.insert(activity.id).inserted else { return }
        let card = activity.attributes.id
        let device = activity.attributes.device
        logLine("card", "watching \(card), \(activity.activityState)")
        let started = cardTokens[card]?.startedMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        Task {
            for await token in activity.pushTokenUpdates {
                cardTokens[card] = Token(device: device, token: token.hex, startedMs: started)
                logLine("card", "iOS gave the token of \(card)")
                await Model.shared.sendPush()
            }
        }
        Task {
            for await state in activity.activityStateUpdates where state == .ended || state == .dismissed {
                logLine("card", "\(card) \(state)")
                guard cardTokens.removeValue(forKey: card) != nil else { return }
                if let on = device ?? Model.shared.home.devices.first?.id { shown[on] = nil }
                await Model.shared.sendPush()
            }
        }
    }

    func registered(_ token: Data) {
        deviceToken = token.hex
        Task { await Model.shared.sendPush() }
    }

    func setup() async -> PushSetup {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        let now: NotifyLeave = switch settings.authorizationStatus {
        case .authorized: .allowed
        case .notDetermined: .notAsked
        default: .denied
        }
        if leave != now {
            leave = now
            logLine("push", "iOS says notifications are \(now)", now == .allowed ? .info : .warn)
        }
        return PushSetup(
            deviceToken: settings.authorizationStatus == .authorized ? deviceToken : nil, startToken: startToken,
            card: nil, cardsAllowed: ActivityAuthorizationInfo().areActivitiesEnabled, notify: notify,
            sound: sound, showCard: showCard, leave: now)
    }

    /// The newest card of each device. `first` has those that do not say whose they are.
    func tokens(_ first: String?) -> [DeviceToken] {
        var newest: [String: DeviceToken] = [:]
        for (id, card) in cardTokens.sorted(by: { $0.value.startedMs < $1.value.startedMs }) {
            guard let device = card.device ?? first else { continue }
            newest[device] = DeviceToken(
                device: device, card: CardToken(cardId: id, token: card.token, startedMs: card.startedMs))
        }
        return Array(newest.values)
    }

    /// A card draws an icon only from a file, which it did not have before.
    func iconCame() {
        shown = [:]
        homeChanged()
    }

    func cameToFront() {
        Model.shared.icons.cameToFront()
        homeChanged()
        Task { await Model.shared.sendPush() }
    }

    // MARK: The card itself

    /// With the app open the cards follow Home at once; otherwise the devices' pushes change them.
    func homeChanged() {
        let model = Model.shared
        guard showCard, let cards = model.phone?.cards() else { return }
        for one in cards where model.device(one.device)?.current == true && one.card != shown[one.device] {
            if let card = one.card {
                show(card, of: one.device)
            } else {
                shown[one.device] = nil
                end(Set(live(one.device).map(\.id)))
            }
        }
        // A device that is no longer paired can't end its own.
        let known = Set(cards.map(\.device))
        guard !known.isEmpty else { return }
        let left = Activity<FeresaCard>.activities.filter { $0.attributes.device.map { !known.contains($0) } ?? false }
        if !left.isEmpty { end(Set(left.map(\.id))) }
    }

    private func live(_ device: String) -> [Activity<FeresaCard>] {
        let first = Model.shared.home.devices.first?.id
        return Activity<FeresaCard>.activities.filter { $0.isLive && ($0.attributes.device ?? first) == device }
    }

    func show(_ card: Card, of device: String) {
        guard ActivityAuthorizationInfo().areActivitiesEnabled, var state = card.state else { return }
        state.answer = Model.shared.cardAnswer(card.itemId)
        let content = ActivityContent(state: state, staleDate: nil)
        var there = live(device)
        if Model.shared.isInFront, there.contains(where: isOld) {
            end(Set(there.map(\.id)))
            there = []
        }
        if there.isEmpty {
            // iOS lets only an app in front start one.
            guard Model.shared.isInFront else { return }
            #if targetEnvironment(simulator)
            // Unsigned, so without the push rights a card with a token needs.
            let push: PushType? = nil
            #else
            let push: PushType? = .token
            #endif
            do {
                let id = UUID().uuidString
                _ = try Activity.request(attributes: FeresaCard(id: id, device: device), content: content, pushType: push)
                logLine("card", "started \(id)")
            } catch {
                return logLine("card", "iOS would not start one: \((error as NSError).code)", .warn)
            }
        }
        logLine("card", "shows \(state.kind.rawValue), waiting: \(state.waiting), working: \(state.working)")
        shown[device] = card
        let old = Set(there.map(\.id))
        if old.isEmpty { return }
        Task {
            for activity in Activity<FeresaCard>.activities where old.contains(activity.id) {
                await activity.update(content)
            }
        }
    }

    /// iOS ends a card after 8 hours, so one near that is replaced while the app can start another.
    private func isOld(_ activity: Activity<FeresaCard>) -> Bool {
        guard let started = cardTokens[activity.attributes.id]?.startedMs else { return false }
        return Date().timeIntervalSince1970 - Double(started) / 1000 > 7.75 * 3600
    }

    func endAll() {
        shown = [:]
        end(Set(Activity<FeresaCard>.activities.map(\.id)))
    }

    /// By id, so that a card started right after is not ended with them.
    private func end(_ ids: Set<String>) {
        Task {
            for activity in Activity<FeresaCard>.activities where ids.contains(activity.id) {
                await activity.end(nil, dismissalPolicy: .immediate)
            }
        }
    }

    /// The tokens belonged to the devices that are gone. iOS does not repeat the one that starts cards, so it stays.
    func forget() {
        deviceToken = nil
        cardTokens = [:]
        endAll()
    }

    fileprivate func say(_ answer: CardAnswer, about item: String) async {
        for activity in Activity<FeresaCard>.activities where activity.content.state.item == item {
            var state = activity.content.state
            state.answer = answer
            await activity.update(.init(state: state, staleDate: nil))
        }
        // So that the next change of Home is drawn even if it is the same card.
        shown = [:]
    }
}

/// What a button on the card does, in the app, which iOS may have started for it.
func answerFromCard(thread: String, item: String, device: String?, allow: Bool) async {
    let cards = Model.shared.cards
    logLine("card", "button pressed for \(item)")
    await cards.say(allow ? .allowing : .denying, about: item)
    let outcome = await Model.shared.answer(thread: thread, item: item, on: device, allow ? .allow : .deny)
    await cards.say(CardAnswer(outcome), about: item)
}

private extension Activity {
    var isLive: Bool { activityState == .active || activityState == .stale }
}

private extension CardAnswer {
    init(_ outcome: Model.Outcome) {
        guard case .answered(let answered) = outcome else {
            self = .unsent
            return
        }
        self = switch answered.state {
        case .pending: .unsent
        case .expired: .gone
        case _ where !answered.yours: .elsewhere
        case .allowed, .allowedForSession: .allowed
        case .denied: .denied
        }
    }
}

private extension Card {
    var state: FeresaCard.ContentState? {
        let words = CardWords(
            title: text.title, detail: text.detail,
            sessions: text.sessions.map(CardWords.Line.init), more: Int(text.more), device: text.device,
            asks: text.asks.map(CardWords.Line.init))
        guard let sealed = Secrets.seal(words) else { return nil }
        let kind: FeresaCard.Kind = switch self.kind {
        case .permission: .permission
        case .open: .open
        case .working: .working
        }
        return .init(
            kind: kind, thread: threadId, item: itemId, waiting: Int(waiting), working: Int(working), cut: cut,
            sealed: sealed)
    }
}

private extension CardWords.Line {
    init(_ line: CardLine) {
        self.init(title: line.title, project: line.project, icon: line.icon, plan: line.plan.map(Steps.init))
    }
}

extension Steps {
    init(_ plan: PlanProgress) { self.init(done: Int(plan.done), steps: Int(plan.steps)) }
}

private extension Data {
    var hex: String { map { String(format: "%02x", $0) }.joined() }
}
