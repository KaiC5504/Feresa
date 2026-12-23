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
    var island = Cards.read("island", true) {
        didSet {
            UserDefaults.standard.set(island, forKey: "island")
            logLine("card", "island switched: \(island)")
            Common.turn(.island, on: island)
            drawAgain()
        }
    }
    /// What the owner chose in iOS, which the switches cannot change.
    private(set) var notificationsAllowed = true

    // Kept over a restart: iOS hands tokens over some seconds after a launch, and telling the PC there are none
    // until then would make it start a second card.
    @ObservationIgnored private var deviceToken = UserDefaults.standard.string(forKey: "deviceToken") {
        didSet { UserDefaults.standard.set(deviceToken, forKey: "deviceToken") }
    }
    @ObservationIgnored private var startToken = UserDefaults.standard.string(forKey: "startToken") {
        didSet { UserDefaults.standard.set(startToken, forKey: "startToken") }
    }
    @ObservationIgnored private var cardToken = Cards.savedCard() {
        didSet {
            let card = cardToken.map { ["id": $0.cardId, "token": $0.token, "started": $0.startedMs] as [String: Any] }
            UserDefaults.standard.set(card, forKey: "card")
        }
    }
    @ObservationIgnored private var watched = Set<String>()
    @ObservationIgnored private var shown: Card?

    private static func read(_ name: String, _ fallback: Bool) -> Bool {
        UserDefaults.standard.object(forKey: name) as? Bool ?? fallback
    }

    private static func savedCard() -> CardToken? {
        guard let card = UserDefaults.standard.dictionary(forKey: "card"), let id = card["id"] as? String,
              let token = card["token"] as? String, let started = card["started"] as? Int64,
              Activity<FeresaCard>.activities.contains(where: { $0.attributes.id == id && $0.isLive }) else { return nil }
        return CardToken(cardId: id, token: token, startedMs: started)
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
        // One a PC started that was never told of the unpairing.
        if Model.shared.isUnpaired { return end([activity.id]) }
        guard watched.insert(activity.id).inserted else { return }
        let card = activity.attributes.id
        logLine("card", "watching \(card), \(activity.activityState)")
        let started = cardToken?.cardId == card ? cardToken!.startedMs : Int64(Date().timeIntervalSince1970 * 1000)
        Task {
            for await token in activity.pushTokenUpdates {
                cardToken = CardToken(cardId: card, token: token.hex, startedMs: started)
                logLine("card", "iOS gave the token of \(card)")
                await Model.shared.sendPush()
            }
        }
        Task {
            for await state in activity.activityStateUpdates where state == .ended || state == .dismissed {
                logLine("card", "\(card) \(state)")
                guard cardToken?.cardId == card else { return }
                cardToken = nil
                shown = nil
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
        notificationsAllowed = settings.authorizationStatus != .denied
        return PushSetup(
            deviceToken: settings.authorizationStatus == .authorized ? deviceToken : nil, startToken: startToken,
            card: cardToken, cardsAllowed: ActivityAuthorizationInfo().areActivitiesEnabled, notify: notify,
            sound: sound, showCard: showCard)
    }

    func cameToFront() {
        homeChanged()
        Task { await Model.shared.sendPush() }
    }

    // MARK: The card itself

    /// With the app open the card follows Home at once; otherwise the PC's pushes change it.
    func homeChanged() {
        guard showCard, Model.shared.home.current else { return }
        let card = Model.shared.card
        guard card != shown else { return }
        guard let card else { return endAll() }
        show(card)
    }

    func show(_ card: Card) {
        guard ActivityAuthorizationInfo().areActivitiesEnabled, var state = card.state else { return }
        state.answer = Model.shared.cardAnswer(card.itemId)
        let content = ActivityContent(state: state, staleDate: nil)
        if Model.shared.isInFront, isOld { endAll() }
        let live = !(Model.shared.isInFront && isOld) && Activity<FeresaCard>.activities.contains { $0.isLive }
        if !live {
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
                _ = try Activity.request(attributes: FeresaCard(id: id), content: content, pushType: push)
                logLine("card", "started \(id)")
            } catch {
                return logLine("card", "iOS would not start one: \((error as NSError).code)", .warn)
            }
        }
        logLine("card", "shows \(state.kind.rawValue), waiting: \(state.waiting), working: \(state.working)")
        shown = card
        if !live { cardToken = nil }
        if live { Task { for activity in Activity<FeresaCard>.activities { await activity.update(content) } } }
    }

    /// iOS ends a card after 8 hours, so one near that is replaced while the app can start another.
    private var isOld: Bool {
        guard let cardToken else { return false }
        return Date().timeIntervalSince1970 - Double(cardToken.startedMs) / 1000 > 7.75 * 3600
    }

    private func drawAgain() {
        Task {
            for activity in Activity<FeresaCard>.activities where activity.isLive {
                var state = activity.content.state
                state.drawing = (state.drawing ?? 0) + 1
                await activity.update(.init(state: state, staleDate: nil))
            }
        }
    }

    func endAll() {
        shown = nil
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

    /// The tokens belonged to the PC that is gone. iOS does not repeat the one that starts cards, so it stays.
    func forget() {
        deviceToken = nil
        cardToken = nil
        endAll()
    }

    fileprivate func say(_ answer: CardAnswer, about item: String) async {
        for activity in Activity<FeresaCard>.activities where activity.content.state.item == item {
            var state = activity.content.state
            state.answer = answer
            await activity.update(.init(state: state, staleDate: nil))
        }
        // So that the next change of Home is drawn even if it is the same card.
        shown = nil
    }
}

/// What a button on the card does, in the app, which iOS may have started for it.
func answerFromCard(thread: String, item: String, allow: Bool) async {
    let cards = Model.shared.cards
    logLine("card", "button pressed for \(item)")
    await cards.say(allow ? .allowing : .denying, about: item)
    let outcome = await Model.shared.answer(thread: thread, item: item, allow ? .allow : .deny)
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
            sessions: text.sessions.map { .init(title: $0.title, line: $0.line) }, more: Int(text.more))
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

private extension Data {
    var hex: String { map { String(format: "%02x", $0) }.joined() }
}
