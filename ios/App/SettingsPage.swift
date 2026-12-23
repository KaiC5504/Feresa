import FeresaLink
import SwiftUI

struct SettingsPage: View {
    @Environment(Model.self) private var model
    @Environment(\.openURL) private var openURL
    @AppStorage(Lock.setting) private var faceID = false
    @State private var asksToUnpair = false

    var body: some View {
        @Bindable var cards = model.cards
        @Bindable var log = Log.shared
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                group {
                    row {
                        HStack(spacing: 12) {
                            words(model.home.pcName, link)
                            if case .connected = model.home.link { Circle().fill(.white).frame(width: 7, height: 7) }
                        }
                    }
                }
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
                    row { Toggle(isOn: $cards.notify) { words("Notify me", "Permissions, questions and plans") } }
                    line
                    row { Toggle(isOn: $cards.sound) { words("Sound", nil) } }
                    line
                    row { Toggle(isOn: $cards.showCard) { words("Card on the lock screen", "While agents work or wait") } }
                    line
                    row { Toggle(isOn: $cards.island) { words("Dynamic Island", "While Feresa is not open") } }
                        .disabled(!cards.showCard)
                        .opacity(cards.showCard ? 1 : 0.45)
                }
                Text("Finished and failed work never notifies you.")
                    .type(14)
                    .foregroundStyle(Color.text3)
                    .padding(.init(top: 9, leading: 32, bottom: 0, trailing: 32))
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
                            words("Logs to your PC", "Sent by itself on the same Wi-Fi, never what chats say")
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
            Text("To connect again, scan a new code on your PC.")
        }
        .onChange(of: model.lock.covers) { _, covers in if covers { asksToUnpair = false } }
        .task { await model.sendPush() }
    }

    private var link: String {
        switch model.home.link {
        case .connected(.sameNetwork): "Connected, same Wi-Fi"
        case .connected(.internet): "Connected over the internet"
        case .connected(.relay): "Connected through a relay"
        case .connecting: "Connecting…"
        case .away, .unpaired: "Can't reach it"
        }
    }

    /// Turning it on or off needs the face it is about.
    private func setFaceID(_ on: Bool) async {
        if await Lock.confirm(on ? "Lock Feresa" : "Stop locking Feresa") { faceID = on }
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
