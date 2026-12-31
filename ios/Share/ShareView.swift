import SwiftUI

/// What the owner shared, as it gets ready to go.
@Observable final class Sharing {
    enum State { case unpaired, copying, ready, failed }

    var state = State.copying
    let total: Int
    var copied = 0
    var unread = 0
    let devices: [Shares.Setup.Device]
    var picked: String?
    /// Another folder than the app's own pick for a device, for this share only.
    private var folders: [String: String?] = [:]
    let photos: Bool
    var done: () -> Void = {}
    var cancel: () -> Void = {}

    var device: Shares.Setup.Device? { devices.first { $0.id == picked } ?? devices.first }

    func folder(on device: Shares.Setup.Device) -> String? { folders[device.id] ?? device.folder }
    func use(_ folder: String?, on device: Shares.Setup.Device) { folders.updateValue(folder, forKey: device.id) }

    init(total: Int, photos: Bool, setup: Shares.Setup?) {
        self.total = total
        self.photos = photos
        devices = setup?.devices ?? []
        picked = setup?.last
    }
}

struct ShareView: View {
    let sharing: Sharing
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Logo().fill(.white).frame(width: 26, height: 26).accessibilityHidden(true)
                Text("Feresa").type(20, .semibold).tracking(-0.4)
                Spacer()
            }
            .padding(.init(top: 22, leading: 22, bottom: 0, trailing: 22))
            ScrollView {
                VStack(spacing: 16) {
                    Icon(icon, size: 40)
                        .foregroundStyle(Color.text2)
                        .frame(width: 84, height: 84)
                        .background(Color.raised, in: .rect(cornerRadius: 24, style: .continuous))
                    Text(title).type(21, .semibold).tracking(-0.3).padding(.top, 6)
                    if sharing.state == .copying { MoveBar(fraction: fraction).frame(maxWidth: 220) }
                    Text(words).type(16).foregroundStyle(Color.text2)
                    if sharing.devices.count > 1, [.copying, .ready].contains(sharing.state) { devices.padding(.top, 4) }
                    if sharing.devices.count == 1, let device = sharing.device, [.copying, .ready].contains(sharing.state) {
                        if hasChoice(device) { chips(device, inset: 0) }
                    }
                    if sharing.unread > 0, sharing.state != .copying, sharing.state != .failed {
                        Text(sharing.unread == 1 ? "One could not be read and is left out." : "\(sharing.unread) could not be read and are left out.")
                            .type(15).foregroundStyle(Color.failed)
                    }
                }
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
                .padding(.init(top: 64, leading: 32, bottom: 24, trailing: 32))
            }
            .scrollBounceBehavior(.basedOnSize)
            HStack(spacing: 10) {
                switch sharing.state {
                case .unpaired, .failed:
                    Button("Close") { sharing.cancel() }.buttonStyle(PillButton(main: true))
                case .copying, .ready:
                    Button("Cancel") { sharing.cancel() }.buttonStyle(PillButton())
                    Button("Done") { sharing.done() }.buttonStyle(PillButton(main: true))
                        .disabled(sharing.state == .copying)
                }
            }
            .padding(.init(top: 10, leading: 16, bottom: 16, trailing: 16))
        }
        .background(alignment: .top) { Sky().ignoresSafeArea() }
        .background(Color.page.ignoresSafeArea())
        .foregroundStyle(Color.text1)
        .animation(still ? nil : .glide, value: sharing.state)
        .preferredColorScheme(.dark)
    }

    private var devices: some View {
        VStack(spacing: 0) {
            ForEach(sharing.devices) { device in
                let on = device.id == sharing.device?.id
                if device.id != sharing.devices.first?.id { Rectangle().fill(Color.hair).frame(height: 1) }
                Button { sharing.picked = device.id } label: {
                    HStack(spacing: 14) {
                        Icon(device.laptop ? .laptop : .desktop, size: 23).foregroundStyle(Color.text2).frame(width: 26)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(device.name).type(16.5)
                            if !on || !hasChoice(device) {
                                Text(PcPath.name(sharing.folder(on: device))).type(14).foregroundStyle(Color.text3)
                            }
                        }
                        .lineLimit(1)
                        Spacer(minLength: 8)
                        Icon(.check, size: 19).opacity(on ? 1 : 0)
                    }
                    .frame(minHeight: 60)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
                .padding(.horizontal, 16)
                if on, hasChoice(device) { chips(device, inset: 16).padding(.bottom, 12) }
            }
        }
        .surface()
        .clipShape(.rect(cornerRadius: 20, style: .continuous))
    }

    private func hasChoice(_ device: Shares.Setup.Device) -> Bool { device.favourites?.isEmpty == false }

    private func chips(_ device: Shares.Setup.Device, inset: CGFloat) -> some View {
        FolderChips(folder: sharing.folder(on: device), favourites: device.favourites ?? [], inset: inset) {
            sharing.use($0, on: device)
        } rest: {}
    }

    private var fraction: Double { Double(sharing.copied) / Double(max(sharing.total, 1)) }

    private var icon: IconName {
        switch sharing.state {
        case .unpaired: .phoneOff
        case .failed: .warn
        case .copying, .ready: sharing.photos ? .image : .file
        }
    }

    private var title: String {
        let ready = sharing.total - sharing.unread
        let what = switch (sharing.photos, sharing.state == .copying ? sharing.total : ready) {
        case (true, 1): "1 photo"
        case (true, let count): "\(count) photos"
        case (false, 1): "1 file"
        case (false, let count): "\(count) files"
        }
        return switch sharing.state {
        case .unpaired: "Pair your PC first"
        case .failed: "This can't be sent"
        case .copying: "Getting \(what) ready"
        case .ready: "\(what) ready"
        }
    }

    private var words: String {
        switch sharing.state {
        case .unpaired: "Open Feresa and scan the code on your PC. Then share this again."
        case .failed: "Nothing of it could be read."
        case .copying: "\(sharing.copied) of \(sharing.total)"
        case .ready where sharing.devices.count > 1: "Goes as soon as you open Feresa. To which device?"
        case .ready: "Goes to \(PcPath.name(sharing.device.flatMap(sharing.folder))) on your PC, as soon as you open Feresa."
        }
    }
}
