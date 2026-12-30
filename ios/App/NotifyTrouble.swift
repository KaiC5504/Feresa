import FeresaLink
import SwiftUI

/// A device that cannot notify this iPhone.
struct SilentDevice: Identifiable {
    let device: PairedDevice
    let why: NotifyTrouble

    var id: String { device.id }
}

extension Model {
    /// What iOS allows and the switch here say is known better here than on a device, so its word on those is left out.
    var silentDevices: [SilentDevice] {
        var silent: [SilentDevice] = []
        for device in home.devices {
            guard let why = device.notifyTrouble else { continue }
            switch why {
            case .switchedOff, .denied, .notAsked: continue
            // iOS gives no token either while it does not allow notifications.
            case .noToken where cards.leave == .denied || cards.leave == .notAsked: continue
            default: silent.append(SilentDevice(device: device, why: why))
            }
        }
        return silent
    }

    /// What Home says of it; nothing while the owner wants none, or while iOS is asking them.
    var notifyFault: String? {
        guard cards.notify, cards.leave != .notAsked else { return nil }
        let silent = silentDevices
        if cards.leave == .denied || (!silent.isEmpty && silent.count == home.devices.count) {
            return "Notifications can't reach this iPhone"
        }
        guard let first = silent.first else { return nil }
        return silent.count == 1
            ? "\(first.device.name) can't notify this iPhone" : "\(silent.count) devices can't notify this iPhone"
    }
}

/// One slim line on Home, which leads to the Settings that say why.
struct NotifyLine: View {
    @Environment(Model.self) private var model

    var body: some View {
        if let fault = model.notifyFault {
            Button { model.path.append(.settings) } label: {
                HStack(spacing: 12) {
                    Text(fault).type(15, .medium).foregroundStyle(Color.moon).multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                    Text("See why").type(15).foregroundStyle(Color.text2).fixedSize()
                }
                .padding(.horizontal, 20)
                .frame(minHeight: 44)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .transition(.opacity)
        }
    }
}

/// Why notifications do not arrive and what to do, above the switches in Settings.
struct NotifyRows: View {
    @Environment(Model.self) private var model

    var body: some View {
        if model.cards.leave == .notAsked {
            Button { Task { await model.askToNotify() } } label: {
                row("Notifications are not allowed yet", "Tap to allow them").contentShape(.rect)
            }
            .buttonStyle(.plain)
            line
        }
        ForEach(model.silentDevices) { silent in
            row(silent.why.title(silent.device.name), silent.why.remedy)
            line
        }
    }

    private func row(_ title: String, _ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(title).type(16.5).foregroundStyle(Color.moon)
            Text(detail).type(14).foregroundStyle(Color.text2)
        }
        .multilineTextAlignment(.leading)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, minHeight: 62, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    private var line: some View { Rectangle().fill(Color.hair).frame(height: 1) }
}

private extension NotifyTrouble {
    func title(_ device: String) -> String {
        switch self {
        case .noKey: "\(device) has no push key"
        case .keyRefused: "Apple refuses \(device)'s push key"
        case .appleAway: "\(device) can't reach Apple"
        case .noToken: "\(device) can't notify this iPhone yet"
        case .switchedOff, .denied, .notAsked, .unknown: "\(device) can't notify this iPhone"
        }
    }

    var remedy: String {
        switch self {
        case .noKey: "Without one it can't notify you. On it, open Devices, your iPhone, Choose a key."
        case .appleAway: "Notifications go through Apple. Check its internet. It keeps trying by itself."
        case .noToken: "iOS has not said where to send them. Check the internet here, then open Feresa again."
        case .keyRefused, .switchedOff, .denied, .notAsked, .unknown:
            "On it, open Devices, then your iPhone, to see why."
        }
    }
}
