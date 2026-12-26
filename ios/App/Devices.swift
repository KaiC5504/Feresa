import FeresaLink
import SwiftUI

extension PairedDevice: @retroactive Identifiable {}

extension PairedDevice {
    var icon: String { laptop ? "laptopcomputer" : "desktopcomputer" }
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
        if let session = home.sessions.first(where: { $0.threadId == thread }) { return device(home.on[session.sessionId]) }
        return phone?.deviceOf(threadId: thread) ?? home.devices.first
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
            Image(systemName: device.icon).type(12.5).accessibilityHidden(true)
            Text(device.isAway ? "\(device.name), off" : device.name).lineLimit(1)
        }
    }
}

/// The devices side by side, to pick one of.
struct DeviceChips: View {
    let picked: String?
    let pick: (PairedDevice) -> Void
    @Environment(Model.self) private var model

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(model.home.devices) { device in
                    let on = device.id == picked
                    Button { withAnimation(.glide) { pick(device) } } label: {
                        HStack(spacing: 7) {
                            Image(systemName: device.icon).type(13.5, .medium)
                            Text(device.name)
                        }
                    }
                    .buttonStyle(ChipButton(on: on))
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
            .padding(.horizontal, 20)
        }
        .scrollIndicators(.hidden)
    }
}
