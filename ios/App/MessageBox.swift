import FeresaLink
import PhotosUI
import SwiftUI

/// Where the owner writes, at the end of the chat: one row until it is written in, then the text has the whole
/// width. Its big button stops the agent while there is nothing to send.
struct MessageBox: View {
    let thread: String
    let about: About?
    @Environment(Model.self) private var model
    @State private var picking = false
    @State private var picked: [PhotosPickerItem] = []
    @State private var loading = 0
    @State private var stopping = false
    @FocusState private var writing: Bool

    private static let mostPhotos = 10
    /// The room a round button takes, with the space around it.
    private static let side: CGFloat = 56
    private var written: Written { model.written[thread] ?? Written() }
    private var room: Int { Self.mostPhotos - written.photos.count - loading }

    private var canStop: Bool { about?.canStop ?? false }
    private var tall: Bool { writing || !written.isEmpty || loading > 0 }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let trouble = model.chatTrouble[thread] {
                Text(trouble).type(14.5).foregroundStyle(Color.failed).padding(.horizontal, 8)
            }
            VStack(spacing: 0) {
                if !written.photos.isEmpty || loading > 0 { photos }
                // The same field in both shapes: a new one would lose the keyboard.
                TextField("Message", text: text, prompt: Text("Message").foregroundStyle(Color.text3), axis: .vertical)
                    .type(18)
                    .lineLimit(1...8)
                    .focused($writing)
                    .padding(.horizontal, tall ? 20 : Self.side + 4)
                    .padding(.top, 17)
                    .padding(.bottom, tall ? Self.side + 8 : 17)
                    .frame(maxWidth: .infinity, minHeight: Self.side, alignment: .leading)
            }
            .overlay(alignment: .bottom) {
                HStack(spacing: 0) {
                    Button { picking = true } label: {
                        Image(systemName: "plus")
                            .type(18)
                            .foregroundStyle(Color.text1)
                            .frame(width: 36, height: 36)
                            .background(Color.button, in: .circle)
                    }
                    .buttonStyle(RoundPress())
                    .disabled(room < 1)
                    .accessibilityLabel("Add photos")
                    if tall, let about { ModelChip(thread: thread, about: about).transition(.opacity) }
                    Spacer(minLength: 0)
                    button
                }
            }
            .contentShape(.rect(cornerRadius: Self.side / 2))
            .onTapGesture { writing = true }
            .background(Color.surface, in: .rect(cornerRadius: Self.side / 2, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: Self.side / 2, style: .continuous).strokeBorder(
                    LinearGradient(
                        colors: [.white.opacity(0.26), .white.opacity(0.09), .white.opacity(0.2)],
                        startPoint: .top, endPoint: .bottom))
                    .allowsHitTesting(false)
            }
            .animation(.glide, value: tall)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("message box")
        .background {
            LinearGradient(
                stops: [.init(color: .page.opacity(0), location: 0), .init(color: .page, location: 0.35)],
                startPoint: .top, endPoint: .bottom
            )
            .ignoresSafeArea()
        }
        .photosPicker(isPresented: $picking, selection: $picked, maxSelectionCount: max(room, 1), matching: .images)
        // It would stand over the cover.
        .onChange(of: model.lock.covers) { _, covers in if covers { picking = false } }
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            Task { await take(items) }
        }
        .onChange(of: canStop) { stopping = false }
    }

    private var text: Binding<String> {
        Binding { written.text } set: { model.written[thread, default: .init()].text = $0 }
    }

    private var stops: Bool { canStop && written.isEmpty && loading == 0 }

    private var button: some View {
        Button {
            if stops { stop() } else { model.send(thread) }
        } label: {
            Image(systemName: stops ? "stop.fill" : "arrow.up")
                .type(stops ? 13 : 17, .bold)
                .foregroundStyle(Color.page)
                .frame(width: 36, height: 36)
                .background(Color.text1, in: .circle)
                .contentTransition(.symbolEffect(.replace))
        }
        .buttonStyle(RoundPress())
        .disabled(model.away || loading > 0 || (stops ? stopping : written.isEmpty))
        .accessibilityLabel(stops ? "Stop" : "Send")
    }

    private func stop() {
        stopping = true
        Task {
            await model.stop(thread)
            stopping = false
        }
    }

    private var photos: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(written.photos) { photo in
                    Image(uiImage: photo.image).resizable().scaledToFill()
                        .frame(width: 72, height: 72)
                        .clipShape(.rect(cornerRadius: 14, style: .continuous))
                        .accessibilityLabel("Photo")
                        .overlay(alignment: .topTrailing) {
                            Button("Remove", systemImage: "xmark") {
                                model.written[thread]?.photos.removeAll { $0.id == photo.id }
                            }
                            .labelStyle(.iconOnly)
                            .type(11, .bold)
                            .frame(width: 24, height: 24)
                            .background(Color.page.opacity(0.8), in: .circle)
                            .padding(4)
                            .contentShape(.rect)
                            .buttonStyle(.plain)
                        }
                }
                ForEach(0..<loading, id: \.self) { _ in
                    ProgressView().frame(width: 72, height: 72)
                        .background(Color.raised, in: .rect(cornerRadius: 14, style: .continuous))
                }
            }
            .padding(.init(top: 12, leading: 12, bottom: 2, trailing: 12))
        }
        .scrollIndicators(.hidden)
    }

    private func take(_ items: [PhotosPickerItem]) async {
        loading += items.count
        for item in items {
            let data = try? await item.loadTransferable(type: Data.self)
            let small = if let data { await Photo.shrink(data) } else { NewPicture?.none }
            if let photo = small.flatMap(Photo.init) {
                model.written[thread, default: .init()].photos.append(photo)
            } else {
                model.chatTrouble[thread] = "One of the photos could not be read."
            }
            loading -= 1
        }
    }
}

private struct RoundPress: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(width: 56, height: 56)
            .contentShape(.rect)
            .opacity(enabled ? 1 : 0.35)
            .scaleEffect(configuration.isPressed ? 0.9 : 1)
            .animation(configuration.isPressed ? .easeOut(duration: 0.07) : .pop, value: configuration.isPressed)
    }
}

/// A message of the owner's that the page does not show yet.
struct WaitingRow: View {
    let message: WaitingMessage
    let thread: String
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            if !message.text.isEmpty { Bubble(text: message.text).opacity(message.refused == nil ? 0.6 : 1) }
            if message.pictures > 0 {
                Label(message.pictures == 1 ? "1 picture" : "\(message.pictures) pictures", systemImage: "photo")
            }
            if let refused = message.refused {
                Text("Not sent. \(refused)").foregroundStyle(Color.failed).multilineTextAlignment(.trailing)
                HStack(spacing: 20) {
                    Button("Delete") { model.discard(message, in: thread) }
                    Button("Edit") { model.takeBack(message, in: thread) }
                }
                .buttonStyle(LineButton())
            } else {
                Text(model.away ? "Goes when your PC is back" : "Sending…")
            }
        }
        .type(14)
        .foregroundStyle(Color.text3)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.leading, 60)
    }
}

/// A word under a row that is a button.
struct LineButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(14.5, .medium)
            .foregroundStyle(Color.text1)
            .frame(minHeight: 32)
            .contentShape(Rectangle().inset(by: -6))
            .opacity(configuration.isPressed ? 0.6 : 1)
    }
}

struct Bubble: View {
    let text: String

    var body: some View {
        Text(text)
            .type(16)
            .foregroundStyle(Color.text1)
            .padding(.horizontal, 15)
            .padding(.vertical, 10)
            .background(Color.raised, in: .rect(cornerRadius: 20, style: .continuous))
            .copies(text, radius: 20)
    }
}
