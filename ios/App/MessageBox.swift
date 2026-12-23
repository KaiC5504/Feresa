import FeresaLink
import PhotosUI
import SwiftUI

/// Where the owner writes, at the end of the chat. Its big button stops the agent while there is nothing to send.
struct MessageBox: View {
    let thread: String
    let canStop: Bool
    @Environment(Model.self) private var model
    @State private var picking = false
    @State private var picked: [PhotosPickerItem] = []
    @State private var loading = 0
    @State private var stopping = false

    private static let mostPhotos = 10
    private var written: Written { model.written[thread] ?? Written() }
    private var room: Int { Self.mostPhotos - written.photos.count - loading }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let trouble = model.chatTrouble[thread] {
                Text(trouble).type(14.5).foregroundStyle(Color.failed).padding(.horizontal, 8)
            }
            VStack(spacing: 0) {
                if !written.photos.isEmpty || loading > 0 { photos }
                HStack(alignment: .bottom, spacing: 0) {
                    Button { picking = true } label: {
                        Image(systemName: "plus").type(19, .medium).foregroundStyle(Color.text2)
                    }
                    .buttonStyle(RoundPress())
                    .disabled(room < 1)
                    .accessibilityLabel("Add photos")
                    TextField("Message", text: text, prompt: Text("Message").foregroundStyle(Color.text3), axis: .vertical)
                        .type(16.5)
                        .lineLimit(1...8)
                        .padding(.vertical, 12)
                    button
                }
            }
            .background(Color.composer, in: .rect(cornerRadius: 23, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 23, style: .continuous).strokeBorder(Color.hair2))
        }
        .padding(.horizontal, 12)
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
                .foregroundStyle(stops ? Color.text1 : .page)
                .frame(width: 34, height: 34)
                .background(stops ? Color.button : .text1, in: .circle)
                .contentTransition(.symbolEffect(.replace))
        }
        .buttonStyle(RoundPress())
        .frame(width: 46, height: 46)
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
            .frame(width: 46, height: 46)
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
