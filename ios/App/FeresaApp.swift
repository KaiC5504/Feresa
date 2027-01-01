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
                    if let to = OpenLink.read(url) { Model.shared.show(thread: to.thread, item: to.item, on: to.device) }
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
        Log.shared.launched()
        Model.shared.start()
        Model.shared.cards.watch()
        if Model.shared.paired { application.registerForRemoteNotifications() }
        return true
    }

    func application(_ app: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        logLine("push", "iOS gave the token for notifications")
        Model.shared.cards.registered(token)
    }

    func application(_ app: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        logLine("push", "iOS gave no token for notifications: \((error as NSError).code)", .error)
    }

    func application(
        _ app: UIApplication, didReceiveRemoteNotification info: [AnyHashable: Any]
    ) async -> UIBackgroundFetchResult {
        logLine("push", "woken by a push")
        async let told: Void = Model.shared.sendPush()
        async let delivered = Model.shared.deliver()
        _ = await (told, delivered)
        return .newData
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        let info = response.notification.request.content.userInfo
        if response.notification.request.content.isAboutFiles {
            logLine("note", "\(response.actionIdentifier) pressed for files")
            if response.actionIdentifier == UNNotificationDefaultActionIdentifier, !Model.shared.isAt(.files) {
                Model.shared.go(to: .files)
            }
            return
        }
        guard let thread = info["thread"] as? String else { return }
        let item = info["item"] as? String ?? ""
        let device = info["device"] as? String
        logLine("note", "\(response.actionIdentifier) pressed for \(item)")
        switch response.actionIdentifier {
        case "allow": await answer(thread, item, device, allow: true)
        case "deny": await answer(thread, item, device, allow: false)
        case UNNotificationDefaultActionIdentifier:
            Model.shared.show(thread: thread, item: item, on: device, since: response.notification.date)
        default: break
        }
    }

    /// The notification is gone once its button is pressed, so one that failed must say so again.
    private func answer(_ thread: String, _ item: String, _ device: String?, allow: Bool) async {
        let model = Model.shared
        let outcome = await model.answer(thread: thread, item: item, on: device, allow ? .allow : .deny)
        let pc = model.pc(of: thread)
        switch outcome {
        case .answered(let answered) where answered.state == .expired:
            await model.note("No longer needed", "Your answer came too late.", thread: thread, item: item)
        case .answered(let answered) where !answered.yours:
            await model.note("Already answered on \(pc)", "Your answer changed nothing.", thread: thread, item: item)
        case .answered: break
        case .kept:
            await model.note(
                "Your answer has not reached \(pc)", "Open Feresa to send it.", thread: thread, item: item,
                final: false)
        case .refused(let why):
            await model.note("\(pc.leading) did not take your answer", why, thread: thread, item: item)
        }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        let info = notification.request.content.userInfo
        if let thread = info["thread"] as? String, let item = info["item"] as? String,
           Model.shared.isShown(thread: thread, item: item) {
            logLine("note", "not shown, on screen already: \(item)")
            return []
        }
        if notification.request.content.isAboutFiles, Model.shared.isShowingFiles { return [] }
        logLine("note", "shown with the app open")
        return [.banner, .list, .sound]
    }
}

struct Root: View {
    @Environment(Model.self) private var model
    @Environment(\.scenePhase) private var phase
    @State private var edge = Bar().edge
    private var lock: Lock { model.lock }

    var body: some View {
        @Bindable var model = model
        ZStack {
            pages
                // Under the cover, but still within reach of VoiceOver and a keyboard.
                .disabled(lock.covers)
                .accessibilityHidden(lock.covers)
            if lock.covers { LockCover(lock: lock) }
        }
        .foregroundStyle(Color.text1)
        .onGeometryChange(for: CGFloat.self) { $0.safeAreaInsets.bottom } action: { below in
            // More than this is the keyboard. An iPhone with a home button has nothing there.
            if below <= 40 { edge = below > 0 ? -10 : 10 }
        }
        .alert("Remove this iPhone on your PC too", isPresented: $model.pcNotTold) {
            Button("OK") {}
        } message: {
            Text("Your PC could not be reached, so it still lists this iPhone. In Feresa on the PC, open Phone and remove it. That removes it from every device.")
        }
        #if DEBUG
        .task { DemoScreen.asked?.show(model) }
        #endif
        .onChange(of: phase, initial: true) { _, now in lock.phaseChanged(now) }
    }

    private var pages: some View {
        @Bindable var model = model
        return ZStack {
            Color.page.ignoresSafeArea()
            if let trouble = model.trouble {
                Text(trouble).foregroundStyle(Color.text2).multilineTextAlignment(.center).padding(40)
            } else if model.paired {
                NavigationStack(path: $model.path) {
                    PlacesPage().navigationDestination(for: Page.self) { page in
                        switch page {
                        // Where one chat takes another's place, as a fork does, SwiftUI would keep the old page.
                        case .chat(let thread): SessionScreen(thread: thread).id(thread)
                        case .ask(let thread, let item): AskPage(thread: thread, item: item)
                        case .file(let thread, let path): FilePage(thread: thread, path: path)
                        case .newSession: NewSessionPage()
                        }
                    }
                }
                .tint(Color.text1)
                .accessibilityHidden(model.asking != nil)
                .overlay { WaitLayer() }
                .environment(\.bar, Bar(edge: edge))
                .fullScreenCover(item: $model.shownPicture) { PictureViewer(link: $0) }
                // It would stand over the cover.
                .onChange(of: lock.covers) { _, covers in if covers { model.shownPicture = nil } }
            } else {
                #if DEBUG
                if let sharing = DemoScreen.asked?.sharing {
                    ShareView(sharing: sharing)
                } else {
                    PairPage(joined: DemoScreen.asked == .joined ? "PC" : nil)
                }
                #else
                PairPage()
                #endif
            }
        }
    }
}

/// Face ID to open Feresa. The cover also hides the chats from the app switcher.
@Observable final class Lock {
    static let setting = "faceID"
    private var locked = UserDefaults.standard.bool(forKey: Lock.setting)
    private var behind = false
    private var asking = false
    /// Turned away once; Face ID leaving the screen makes the app active again, which must not ask for ever.
    private var refused = false

    private var on: Bool { UserDefaults.standard.bool(forKey: Lock.setting) }
    var covers: Bool { on && (locked || behind) }

    func phaseChanged(_ phase: ScenePhase) {
        switch phase {
        case .background:
            behind = true
            locked = on
            refused = false
        case .inactive: behind = !asking
        case .active:
            behind = false
            if locked, !refused { Task { await open() } }
        @unknown default: break
        }
    }

    func open() async {
        guard locked, !asking else { return }
        asking = true
        refused = !(await Lock.confirm("Open Feresa"))
        if !refused { locked = false }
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
                Logo().fill(.white).frame(width: 84, height: 84)
                Spacer()
                Button("Open Feresa") { Task { await lock.open() } }.buttonStyle(PillButton(main: true))
            }
            .padding(24)
        }
    }
}
