import FeresaLink
import PhotosUI
import SwiftUI

/// Where the owner writes, at the end of the chat. Its big button stops the agent while there is nothing to send.
struct MessageBox: View {
    let thread: String
    let about: About?
    @Environment(Model.self) private var model
    @State private var picking = false
    @State private var loading = 0
    @State private var stopping = false

    private var written: Written { model.written[thread] ?? Written() }
    /// The PC does not have this chat before the message that starts it.
    private var starting: Bool { model.waiting[thread]?.contains(where: \.starts) ?? false }

    private var canStop: Bool { about?.canStop ?? false }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let trouble = model.chatTrouble[thread] {
                Text(trouble).type(14.5).foregroundStyle(Color.failed).padding(.horizontal, 8)
            }
            HStack(alignment: .bottom, spacing: 10) {
                PlaceButton()
                box
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("message box")
        .overBar()
        .takesPhotos(for: thread, picking: $picking, loading: $loading)
        .onChange(of: canStop) { stopping = false }
    }

    private var box: some View {
        VStack(spacing: 0) {
            if let rewound = about?.rewound { UndoStrip(thread: thread, rewound: rewound).transition(.opacity) }
            WriteBox(key: thread, prompt: "Message", picking: $picking, loading: loading) {
                if let about { ModelChip(thread: thread, about: about) }
            } button: {
                button
            }
        }
        .keepsKeyboard()
        .animation(.glide, value: about?.rewound)
    }

    private var stops: Bool { canStop && written.isEmpty && loading == 0 }

    private var button: some View {
        BoxButton(stops: stops) { if stops { stop() } else { model.send(thread) } }
            .disabled(loading > 0 || (stops ? stopping || model.isAway(thread) : written.isEmpty || starting))
    }

    private func stop() {
        stopping = true
        Task {
            await model.stop(thread)
            stopping = false
        }
    }
}

/// One row until it is written in, then the text has the whole width, with `chips` under it.
struct WriteBox<Chips: View, Main: View>: View {
    /// Where what is written is kept.
    let key: String
    let prompt: String
    @Binding var picking: Bool
    /// Photos and videos still being read.
    let loading: Int
    var lines = 8
    @ViewBuilder let chips: Chips
    @ViewBuilder let button: Main
    @Environment(Model.self) private var model
    @FocusState private var writing: Bool

    /// The room a round button takes, with the space around it.
    private let side: CGFloat = 56
    private var written: Written { model.written[key] ?? Written() }
    private var tall: Bool { writing || !written.isEmpty || loading > 0 }

    var body: some View {
        VStack(spacing: 0) {
            if !written.photos.isEmpty || !written.videos.isEmpty || loading > 0 { PhotoStrip(key: key, loading: loading) }
            // The same field in both shapes: a new one would lose the keyboard.
            TextField("Message", text: text, prompt: Text(prompt).foregroundStyle(Color.text3), axis: .vertical)
                .type(18)
                .lineLimit(1...lines)
                .focused($writing)
                .accessibilityLabel("Message")
                .padding(.horizontal, tall ? 20 : side + 4)
                // As one row it is as high as its buttons, also with larger text.
                .padding(.top, tall ? 17 : 8)
                .padding(.bottom, tall ? side + 8 : 8)
                .frame(maxWidth: .infinity, minHeight: side, alignment: .leading)
        }
        .overlay(alignment: tall ? .bottom : .center) {
            HStack(spacing: 0) {
                Button { picking = true } label: {
                    Icon(.attach, size: 22)
                        .foregroundStyle(Color.text1)
                        .frame(width: 36, height: 36)
                        .background(Color.button, in: .circle)
                }
                .buttonStyle(RoundPress())
                .disabled(!Photo.fit(written, loading: loading))
                .accessibilityLabel("Add photos or videos")
                if tall {
                    // One view for narrow and wide chips: another would close the panel of the one that is open.
                    ScrollView(.horizontal) { HStack(spacing: 0) { chips } }
                        .scrollIndicators(.hidden)
                        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                        .transition(.opacity)
                }
                Spacer(minLength: 0)
                button
            }
        }
        .contentShape(.rect(cornerRadius: side / 2))
        .onTapGesture { writing = true }
        .background(Color.surface, in: .rect(cornerRadius: side / 2, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: side / 2, style: .continuous).strokeBorder(
                LinearGradient(
                    colors: [.white.opacity(0.26), .white.opacity(0.09), .white.opacity(0.2)],
                    startPoint: .top, endPoint: .bottom))
                .allowsHitTesting(false)
        }
        .animation(.glide, value: tall)
    }

    private var text: Binding<String> {
        Binding { written.text } set: { model.written[key, default: .init()].text = $0 }
    }
}

/// The photos and videos written under `key`, each with a way to remove it.
struct PhotoStrip: View {
    let key: String
    /// Those still being read.
    let loading: Int
    @Environment(Model.self) private var model

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(model.written[key]?.photos ?? []) { photo in
                    Image(uiImage: photo.image).resizable().scaledToFill()
                        .frame(width: 72, height: 72)
                        .clipShape(.rect(cornerRadius: 14, style: .continuous))
                        .accessibilityLabel("Photo")
                        .removable { model.written[key]?.photos.removeAll { $0.id == photo.id } }
                }
                ForEach(model.written[key]?.videos ?? []) { video in
                    VideoTile(image: video.image, length: video.still.length, side: 72)
                        .removable {
                            model.written[key]?.videos.removeAll { $0.id == video.id }
                            video.delete()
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
}

private extension View {
    func removable(_ remove: @escaping () -> Void) -> some View {
        overlay(alignment: .topTrailing) {
            Button(action: remove) { Icon(.close, size: 16, label: "Remove") }
                .frame(width: 24, height: 24)
                .background(Color.page.opacity(0.8), in: .circle)
                .padding(4)
                .contentShape(.rect)
                .buttonStyle(.plain)
        }
    }
}

private struct TakesPhotos: ViewModifier {
    let key: String
    @Binding var picking: Bool
    @Binding var loading: Int
    @State private var picked: [PhotosPickerItem] = []
    @Environment(Model.self) private var model

    func body(content: Content) -> some View {
        let room = Photo.room(model.written[key] ?? Written(), loading: loading)
        content
            .photosPicker(isPresented: $picking, selection: $picked, maxSelectionCount: max(room, 1),
                // As it is: a video made over for older apps takes long and loses in looks.
                matching: .any(of: [.images, .videos]), preferredItemEncoding: .current)
            // It would stand over the cover.
            .onChange(of: model.lock.covers) { _, covers in if covers { picking = false } }
            .onChange(of: picked) { _, items in
                guard !items.isEmpty else { return }
                picked = []
                Task { await take(items) }
            }
    }

    private func take(_ items: [PhotosPickerItem]) async {
        loading += items.count
        for item in items {
            // A Live Photo is both, and goes as its photo.
            if !item.supportedContentTypes.contains(where: { $0.conforms(to: .image) }) {
                if let video = await Files.video(item) {
                    model.written[key, default: .init()].videos.append(video)
                } else {
                    model.chatTrouble[key] = "One of the videos could not be read."
                }
                loading -= 1
                continue
            }
            let data = try? await item.loadTransferable(type: Data.self)
            let small = if let data { await Photo.shrink(data) } else { NewPicture?.none }
            if let photo = small.flatMap(Photo.init) {
                model.written[key, default: .init()].photos.append(photo)
            } else {
                model.chatTrouble[key] = "One of the photos could not be read."
            }
            loading -= 1
        }
    }
}

extension View {
    /// Photos and videos the owner picks join what is written under `key`.
    func takesPhotos(for key: String, picking: Binding<Bool>, loading: Binding<Int>) -> some View {
        modifier(TakesPhotos(key: key, picking: picking, loading: loading))
    }
}

/// The white button at the end of a box.
struct BoxButton: View {
    var stops = false
    let action: () -> Void
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        Button(action: action) {
            ZStack {
                Icon(stops ? .stop : .up, size: 22)
                    .id(stops)
                    .transition(still ? .opacity : .scale(scale: 0.6).combined(with: .opacity))
            }
            .foregroundStyle(Color.page)
            .frame(width: 36, height: 36)
            .background(Color.text1, in: .circle)
            .animation(.glide, value: stops)
        }
        .buttonStyle(RoundPress())
        .accessibilityLabel(stops ? "Stop" : "Send")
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
    @Environment(Model.self) private var model

    private var videos: Transfer? { model.files.videos(of: message.sendId) }

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            if message.videos > 0 {
                VideoLines(
                    message: message.sendId, count: Int(message.videos),
                    progress: message.refused == nil ? videos?.progress ?? 0 : nil)
            }
            if !message.text.isEmpty { Bubble(text: message.text).opacity(message.refused == nil ? 0.6 : 1) }
            if message.pictures > 0 {
                Label(message.pictures == 1 ? "1 picture" : "\(message.pictures) pictures", icon: .image, size: 17)
            }
            WaitingWords(message: message).multilineTextAlignment(.trailing)
            if message.canChange, message.refused != nil || message.videos > 0 || model.device(message.device)?.isAway ?? model.away { WaitingButtons(message: message) }
        }
        .type(14)
        .foregroundStyle(Color.text3)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.leading, 60)
    }
}

/// How a message that is not with the PC yet stands.
struct WaitingWords: View {
    let message: WaitingMessage
    @Environment(Model.self) private var model
    private var device: PairedDevice? { model.device(message.device) }

    var body: some View {
        if let refused = message.refused {
            Text("Not sent. \(refused)").foregroundStyle(Color.failed)
        } else if !(device?.isAway ?? model.away), let videos = model.files.videos(of: message.sendId), videos.moved < videos.bytes {
            Text("Sending, \(FileSize.part(videos.moved, of: videos.bytes))").monospacedDigit()
        } else if !(device?.isAway ?? model.away) {
            Text(message.starts ? "Starting the session…" : "Sending…")
        } else if message.canChange {
            Text("\(message.starts ? "Starts" : "Goes") when \(model.name(device)) is back")
        } else {
            Text("\(model.name(device).leading) may have it already. It is sent again when \(model.name(device)) is back, and arrives once.")
        }
    }
}

struct WaitingButtons: View {
    let message: WaitingMessage
    @Environment(Model.self) private var model

    var body: some View {
        HStack(spacing: 20) {
            Button("Delete") { withAnimation(.glide) { model.discard(message, in: message.threadId) } }
            Button("Edit") { model.takeBack(message, in: message.threadId) }
        }
        .buttonStyle(LineButton())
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

struct Bubble<More: View>: View {
    let text: String
    /// What a press and hold offers below Select text.
    @ViewBuilder var more: More

    var body: some View {
        Text(text)
            .type(16)
            .foregroundStyle(Color.text1)
            .padding(.horizontal, 15)
            .padding(.vertical, 10)
            .background(Color.raised, in: .rect(cornerRadius: 20, style: .continuous))
            .copies(text, radius: 20) { more }
    }
}

extension Bubble<EmptyView> {
    init(text: String) { self.init(text: text) { EmptyView() } }
}
