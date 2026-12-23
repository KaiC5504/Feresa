import UserNotifications

/// Puts back the text that travelled through Apple scrambled.
final class NotificationService: UNNotificationServiceExtension {
    override func didReceive(
        _ request: UNNotificationRequest, withContentHandler deliver: @escaping (UNNotificationContent) -> Void
    ) {
        guard let content = request.content.mutableCopy() as? UNMutableNotificationContent,
              let sealed = content.userInfo["sealed"] as? String,
              let note = Secrets.unseal(sealed, as: Note.self)
        else {
            Common.note(.notify, "a notification's text could not be put back", bad: true)
            return deliver(request.content)
        }
        Common.note(.notify, "notification for \(content.userInfo["item"] as? String ?? "nothing")")
        content.title = note.title
        content.body = note.body
        deliver(content)
    }

    private struct Note: Decodable {
        let title: String
        let body: String
    }
}
