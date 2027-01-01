import FeresaLink
import SwiftUI

extension PairedDevice: @retroactive Identifiable {}

extension PairedDevice {
    var icon: IconName { laptop ? .laptop : .desktop }
    var isAway: Bool { link == .away }

    /// How it stands, for the row of a device that files go to.
    var stands: String {
        switch link {
        case .connected(.sameNetwork): "On, same Wi-Fi"
        case .connected: "On"
        case .connecting: "Connecting…"
        case .away, .unpaired: "Off, goes when it is on"
        }
    }

    var reached: String {
        switch link {
        case .connected(.sameNetwork): "Connected, same Wi-Fi"
        case .connected(.internet): "Connected over the internet"
        case .connected(.relay): "Connected through a relay"
        case .connecting: "Connecting…"
        case .away, .unpaired: "Can't reach it"
        }
    }
}

extension Model {
    /// Only then does anything have to say which device it is about.
    var hasSeveral: Bool { home.devices.count > 1 }

    func device(_ id: String?) -> PairedDevice? { home.devices.first { $0.id == id } }

    func device(of thread: String) -> PairedDevice? {
        if home.devices.count < 2 { return home.devices.first }
        // Home names one chat of each session; the page of another one says which session it is in.
        let session = home.sessions.first { $0.threadId == thread }?.sessionId ?? chats[thread]?.sessionId
        if let session, let id = home.on[session] { return device(id) }
        return phone?.deviceOf(threadId: thread) ?? home.devices.first
    }

    func isOff(_ session: HomeSession) -> Bool {
        guard let id = hasSeveral ? home.on[session.sessionId] : home.devices.first?.id else { return false }
        return off.contains(id)
    }

    func isAway(_ thread: String) -> Bool { device(of: thread)?.isAway ?? away }

    /// What is shown of the chat is how it is now.
    func isCurrent(_ thread: String) -> Bool { device(of: thread)?.current ?? home.current }

    /// What the owner calls it, in the middle of a sentence.
    func name(_ device: PairedDevice?) -> String {
        if hasSeveral, let device { device.name } else { "your PC" }
    }

    func pc(of thread: String) -> String { name(device(of: thread)) }

    /// A chat's project, and its device when there are several.
    func place(_ project: String, of thread: String) -> String {
        guard hasSeveral, let device = device(of: thread) else { return project }
        return project.isEmpty ? device.name : "\(project), \(device.name)"
    }
}

extension String {
    /// As the start of a sentence.
    var leading: String { prefix(1).uppercased() + dropFirst() }
}

/// Which device, on a line with other words.
struct DeviceLabel: View {
    let device: PairedDevice

    var body: some View {
        HStack(spacing: 5) {
            Icon(device.icon, size: 16)
            Text(device.name).lineLimit(1)
        }
    }
}
