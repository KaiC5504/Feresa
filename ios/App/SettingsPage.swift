import FeresaLink
import SwiftUI

struct SettingsPage: View {
    @Environment(Model.self) private var model
    @Environment(\.openURL) private var openURL
    @AppStorage(Lock.setting) private var faceID = false
    @AppStorage(Greeting.name) private var name = ""
    @State private var asksToUnpair = false

    var body: some View {
        @Bindable var cards = model.cards
        @Bindable var log = Log.shared
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                group {
                    ForEach(model.home.devices, id: \.id) { device in
                        if device.id != model.home.devices.first?.id { line }
                        row {
                            HStack(spacing: 14) {
                                Image(systemName: device.icon).type(17).foregroundStyle(Color.text2).frame(width: 26)
                                    .accessibilityHidden(true)
                                words(device.name, device.reached)
                                if case .connected = device.link { Circle().fill(.white).frame(width: 7, height: 7) }
                            }
                        }
                    }
                }
                caption("Any device you pair with one of these in Feresa comes here by itself.")
                heading("You")
                group {
                    row {
                        HStack(spacing: 14) {
                            Text("Your name").type(16.5).fixedSize()
                            TextField("Your name", text: $name, prompt: Text("Not set").foregroundStyle(Color.text3))
                                .type(16.5)
                                .foregroundStyle(Color.text2)
                                .multilineTextAlignment(.trailing)
                                .textContentType(.givenName)
                                .autocorrectionDisabled()
                                .submitLabel(.done)
                                .frame(minHeight: 44)
                        }
                    }
                }
                .keepsKeyboard()
                caption("New session greets you with it. It stays on this iPhone.")
                heading("Notifications")
                group {
                    if !cards.notificationsAllowed {
                        row {
                            Button {
                                if let url = URL(string: UIApplication.openNotificationSettingsURLString) { openURL(url) }
                            } label: {
                                HStack(spacing: 12) {
                                    words("Notifications are off", "Turn them on for Feresa in Settings")
                                    Image(systemName: "chevron.right").foregroundStyle(Color.text3)
                                }
                                .contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                        }
                        line
                    }
                    NotifyRows()
                    row { Toggle(isOn: $cards.notify) { words("Notify me", "Permissions, questions and plans") } }
                    line
                    row { Toggle(isOn: $cards.sound) { words("Sound", nil) } }
                    line
                    row {
                        Toggle(isOn: $cards.showCard) {
                            words(
                                "Dynamic Island and lock screen card",
                                "iOS shows both or neither. With them off, Feresa only sends notifications.")
                        }
                    }
                }
                caption("Finished and failed work never notifies you.")
                heading("Privacy")
                group {
                    row {
                        Toggle(isOn: Binding { faceID } set: { on in Task { await setFaceID(on) } }) {
                            words("Face ID to open Feresa", "A locked phone always asks before Allow")
                        }
                    }
                    line
                    row {
                        Toggle(isOn: $log.on) {
                            words("Logs to your PC", "Sent by itself on the same Wi-Fi")
                        }
                    }
                }
                Button("Unpair this iPhone") { asksToUnpair = true }
                    .buttonStyle(QuietButton(color: .failed))
                    .frame(minHeight: 54)
                    .surface()
                    .padding(.horizontal, 16)
                    .padding(.top, 26)
                Text("Feresa \(AppInfo.this.version)")
                    .type(14)
                    .foregroundStyle(Color.text3)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 18)
            }
            .toggleStyle(Switch())
            .padding(.vertical, 10)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Color.page)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Text("Settings").type(22, .semibold).tracking(-0.4).fixedSize()
                    .accessibilityAddTraits(.isHeader)
            }
            .sharedBackgroundVisibility(.hidden)
        }
        .confirmationDialog("Unpair this iPhone?", isPresented: $asksToUnpair, titleVisibility: .visible) {
            Button("Unpair", role: .destructive) { Task { await model.unpair() } }
        } message: {
            Text(
                model.hasSeveral
                    ? "All your devices forget it. To connect again, scan a new code on one of them."
                    : "To connect again, scan a new code on your PC.")
        }
        .onChange(of: model.lock.covers) { _, covers in if covers { asksToUnpair = false } }
        .task { await model.sendPush() }
    }

    /// Turning it on or off needs the face it is about.
    private func setFaceID(_ on: Bool) async {
        if await Lock.confirm(on ? "Lock Feresa" : "Stop locking Feresa") { faceID = on }
    }

    private func caption(_ text: String) -> some View {
        Text(text).type(14).foregroundStyle(Color.text3)
            .padding(.init(top: 9, leading: 32, bottom: 0, trailing: 32))
    }

    private func heading(_ text: String) -> some View {
        SectionTitle(text: text).padding(.init(top: 20, leading: 20, bottom: 6, trailing: 20))
    }

    private func group(@ViewBuilder _ content: () -> some View) -> some View {
        VStack(spacing: 0, content: content)
            .padding(.horizontal, 16)
            .padding(.vertical, 2)
            .surface()
            .padding(.horizontal, 16)
    }

    private func row(@ViewBuilder _ content: () -> some View) -> some View {
        content().padding(.vertical, 10).frame(maxWidth: .infinity, minHeight: 62)
    }

    private var line: some View { Rectangle().fill(Color.hair).frame(height: 1) }

    private func words(_ title: String, _ detail: String?) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(title).type(16.5)
            if let detail { Text(detail).type(14).foregroundStyle(Color.text3) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
