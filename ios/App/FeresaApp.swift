import LocalAuthentication
import SwiftUI
import UserNotifications

@main
struct FeresaApp: App {
    @UIApplicationDelegateAdaptor(Delegate.self) private var delegate
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Root()
                .preferredColorScheme(.dark)
                .environment(Model.shared)
                .onOpenURL { url in
                    if let to = OpenLink.read(url) { Model.shared.show(thread: to.thread, item: to.item) }
                }
        }
        .onChange(of: phase) { _, now in
            #if DEBUG
            if DemoScreen.asked != nil { return }
            #endif
            switch now {
            case .active: Task { await Model.shared.cameToFront() }
            case .background: Model.shared.leftFront()
            default: break
            }
        }
    }
}

final class Delegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(
        _ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        // The names are `NOTE_ASK` and `NOTE_OPEN` in `crates/phone-protocol/src/push.rs`.
        center.setNotificationCategories([
            UNNotificationCategory(
                identifier: "ASK",
                actions: [
                    UNNotificationAction(identifier: "allow", title: "Allow once", options: .authenticationRequired),
                    UNNotificationAction(identifier: "deny", title: "Deny"),
                ],
                intentIdentifiers: []),
            UNNotificationCategory(identifier: "OPEN", actions: [], intentIdentifiers: []),
        ])
        #if DEBUG
        if DemoScreen.asked != nil { return true }
        #endif
        Model.shared.start()
        Model.shared.cards.watch()
        if Model.shared.paired { application.registerForRemoteNotifications() }
        return true
    }

    func application(_ app: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        Model.shared.cards.registered(token)
    }

    func application(
        _ app: UIApplication, didReceiveRemoteNotification info: [AnyHashable: Any]
    ) async -> UIBackgroundFetchResult {
        await Model.shared.sendPush()
        return .newData
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        let info = response.notification.request.content.userInfo
        guard let thread = info["thread"] as? String else { return }
        let item = info["item"] as? String ?? ""
        switch response.actionIdentifier {
        case "allow": await answer(thread, item, allow: true)
        case "deny": await answer(thread, item, allow: false)
        case UNNotificationDefaultActionIdentifier: Model.shared.show(thread: thread, item: item)
        default: break
        }
    }

    /// The notification is gone once its button is pressed, so one that failed must say so again.
    private func answer(_ thread: String, _ item: String, allow: Bool) async {
        guard await Model.shared.answer(thread: thread, item: item, allow ? .allow : .deny) == nil else { return }
        let note = UNMutableNotificationContent()
        note.title = "Your answer has not reached your PC"
        note.body = "Open Feresa to send it."
        note.userInfo = ["thread": thread, "item": item]
        try? await UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: "unsent-\(item)", content: note, trigger: nil))
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        let thread = notification.request.content.userInfo["thread"] as? String
        // Home and the chat itself already show what it says.
        let shown = switch Model.shared.path.last {
        case nil: true
        case .chat(let open), .ask(let open, _): open == thread
        case .settings: false
        }
        return shown ? [] : [.banner, .sound]
    }
}

struct Root: View {
    @Environment(Model.self) private var model
    @Environment(\.scenePhase) private var phase
    @State private var lock = Lock()

    var body: some View {
        @Bindable var model = model
        ZStack {
            Color.page.ignoresSafeArea()
            if let trouble = model.trouble {
                Text(trouble).foregroundStyle(Color.text2).multilineTextAlignment(.center).padding(40)
            } else if model.paired {
                NavigationStack(path: $model.path) {
                    HomePage().navigationDestination(for: Page.self) { page in
                        switch page {
                        case .chat(let thread): ChatScreen(thread: thread)
                        case .ask(let thread, let item): AskPage(thread: thread, item: item)
                        case .settings: SettingsPage()
                        }
                    }
                }
                .tint(Color.text1)
            } else {
                #if DEBUG
                PairPage(joined: DemoScreen.asked == .joined ? "PC" : nil)
                #else
                PairPage()
                #endif
            }
            if lock.covers { LockCover(lock: lock) }
        }
        .foregroundStyle(Color.text1)
        #if DEBUG
        .task { DemoScreen.asked?.show(model) }
        #endif
        .onChange(of: phase, initial: true) { _, now in lock.phaseChanged(now) }
    }
}

/// Face ID to open Feresa. The cover also hides the chats from the app switcher.
@Observable final class Lock {
    static let setting = "faceID"
    private var locked = UserDefaults.standard.bool(forKey: Lock.setting)
    private var behind = false
    private var asking = false

    private var on: Bool { UserDefaults.standard.bool(forKey: Lock.setting) }
    var covers: Bool { on && (locked || behind) }

    func phaseChanged(_ phase: ScenePhase) {
        switch phase {
        case .background:
            behind = true
            locked = on
        case .inactive: behind = !asking
        case .active:
            behind = false
            if locked { Task { await open() } }
        @unknown default: break
        }
    }

    func open() async {
        guard locked, !asking else { return }
        asking = true
        if await Lock.confirm("Open Feresa") { locked = false }
        asking = false
    }

    static func confirm(_ why: String) async -> Bool {
        (try? await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: why)) ?? false
    }
}

private struct LockCover: View {
    let lock: Lock

    var body: some View {
        ZStack(alignment: .top) {
            Color.page.ignoresSafeArea()
            Sky().ignoresSafeArea()
            VStack(spacing: 28) {
                Spacer()
                Fin().fill(.white).frame(width: 84, height: 84)
                Spacer()
                Button("Open Feresa") { Task { await lock.open() } }.buttonStyle(PillButton(main: true))
            }
            .padding(24)
        }
    }
}
