import FeresaLink
import Foundation
import UserNotifications

extension Model {
    private static let finalNote = "final-"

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
    func clearAnswered() {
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
}
