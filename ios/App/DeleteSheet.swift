import FeresaLink
import SwiftUI

/// A session to delete, and what the sheet says of it.
struct Removal: Identifiable {
    enum Step {
        case ask
        case kept(String)
        /// It is deleted, but this of it is still on its device.
        case stays(String)
    }

    let session: HomeSession
    var step = Step.ask
    let id = UUID()
}

extension Model {
    /// Takes the session off Home at once. It comes back with the reason when its device keeps it.
    func delete(_ session: HomeSession) async {
        let time = MoreTime()
        defer { time.end() }
        withAnimation(.leave) { _ = deleting.insert(session.sessionId) }
        do {
            let note = try await deleted(session)
            feel()
            if let note { removal = Removal(session: session, step: .stays(note)) }
        } catch {
            logLine("session", "could not delete \(session.sessionId): \(error.kind)", .warn)
            let why = switch error {
            case PhoneError.OutOfReach:
                "\(pc(of: session.threadId).leading) did not answer. If it deleted the session all the same, it leaves Home by itself."
            default: error.localizedDescription
            }
            withAnimation(.glide) { _ = deleting.remove(session.sessionId) }
            removal = Removal(session: session, step: .kept(why))
        }
    }

    private func deleted(_ session: HomeSession) async throws -> String? {
        #if DEBUG
        if demo != nil {
            // At once, when the sheet that asked is still on its way out.
            if session.title == "Old logs" { throw PhoneError.Failed(message: "Something is still running in it.") }
            try? await Task.sleep(for: .seconds(1))
            return nil
        }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.deleteSession(sessionId: session.sessionId)
    }
}

extension Animation {
    /// For a row that leaves its list.
    static let leave = Animation.timingCurve(0.22, 1, 0.36, 1, duration: 0.34)
}

/// Stands where a row's time was once the session is safe to remove.
struct BinButton: View {
    static let width: CGFloat = 48
    let session: HomeSession
    @Environment(Model.self) private var model

    var body: some View {
        Button { model.removal = Removal(session: session) } label: {
            Icon(.bin, size: 20)
                .foregroundStyle(Color.text2)
                .frame(width: Self.width)
                .frame(minHeight: 48, maxHeight: .infinity)
                .contentShape(.rect)
        }
        .buttonStyle(BinStyle())
        .accessibilityLabel("Safe to remove")
        .accessibilityValue(session.title)
        .accessibilityHint("Asks before it deletes the session")
    }

    private struct BinStyle: ButtonStyle {
        func makeBody(configuration: Configuration) -> some View {
            configuration.label.modifier(Squash(pressed: configuration.isPressed, to: 0.9))
        }
    }
}

struct DeleteSheet: View {
    let removal: Removal
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var size
    @State private var height: CGFloat = 330
    @State private var foot: CGFloat = 86

    private var session: HomeSession { removal.session }
    private var device: String { model.pc(of: session.threadId) }
    private var away: Bool { model.isAway(session.threadId) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                Text(session.title).type(20, .semibold).tracking(-0.3).accessibilityAddTraits(.isHeader)
                words
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.init(top: 30, leading: 20, bottom: 12, trailing: 20))
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            buttons
                .padding(.init(top: 8, leading: 20, bottom: 12, trailing: 20))
                .background(Color.sheet)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { foot = $0 }
        }
        .foregroundStyle(Color.text1)
        .presentationDetents([.height(height + foot)])
        .presentationBackground(Color.sheet)
        .presentationCornerRadius(36)
        .presentationDragIndicator(.visible)
    }

    @ViewBuilder private var words: some View {
        switch removal.step {
        case .ask:
            line("Its work is done and safe to remove.")
            VStack(alignment: .leading, spacing: 0) {
                fact("No work would be lost")
                fact(session.pull?.state == .merged ? "Its pull request is merged" : "No merge is waiting")
                fact("Nothing is running")
            }
            .padding(.top, 10)
            if away {
                Text("\(device.leading) can't be reached right now. You can delete it once it is back.")
                    .type(15).foregroundStyle(Color.failed).padding(.top, 6)
            }
        case .kept(let why):
            line("It was not deleted. \(why)")
            line("You can also delete it in Feresa on \(device).")
        case .stays(let what):
            line("The session is deleted. \(what)")
        }
    }

    private func line(_ words: String) -> some View {
        Text(words).type(16).foregroundStyle(Color.text2)
    }

    private func fact(_ words: String) -> some View {
        HStack(spacing: 10) {
            Icon(.check, size: 18).foregroundStyle(Color.added)
            Text(words).type(16).foregroundStyle(Color(hex: 0xd6d6d6))
        }
        .frame(minHeight: 34)
    }

    @ViewBuilder private var buttons: some View {
        if case .ask = removal.step {
            let side = size.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: 10)) : AnyLayout(HStackLayout(spacing: 10))
            side {
                Button("Keep") { dismiss() }.buttonStyle(WideButton())
                Button("Delete session") {
                    // Not by `dismiss`, which could take a quick refusal away with it.
                    model.removal = nil
                    Task { await model.delete(session) }
                }
                .buttonStyle(WideButton(white: true))
                .disabled(away)
            }
        } else {
            Button("OK") { dismiss() }.buttonStyle(WideButton())
        }
    }
}
