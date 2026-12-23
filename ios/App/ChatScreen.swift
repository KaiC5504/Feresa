import FeresaLink
import SwiftUI

struct ChatScreen: View {
    let thread: String
    @Environment(Model.self) private var model
    @State private var trouble: String?
    @State private var drawn = Drawn()

    var body: some View {
        let page = model.chat(thread)
        ScrollView {
            if let page {
                LazyVStack(alignment: .leading, spacing: 16) {
                    if page.firstItem > 0 {
                        ProgressView().frame(maxWidth: .infinity).id("older")
                            .task(id: Older(from: page.firstItem, current: model.home.current)) { await model.older(thread) }
                    }
                    ForEach(page.rows, id: \.id) { row in
                        RowView(row: row).onAppear { drawn.rows += 1 }
                    }
                    if page.mark == .running {
                        HStack(spacing: 10) {
                            StatusMark(kind: .running)
                            Text("Working…").type(15).foregroundStyle(Color.frost)
                        }
                    }
                }
                .padding(.horizontal, 18)
                .padding(.vertical, 12)
            } else {
                Text(trouble ?? (model.away ? "Can't reach your PC, and this chat is not saved on your iPhone." : "Opening…"))
                    .foregroundStyle(Color.text2)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.init(top: 180, leading: 40, bottom: 0, trailing: 40))
            }
        }
        .defaultScrollAnchor(page == nil ? .top : .bottom)
        .background(Color.page)
        .safeAreaInset(edge: .top, spacing: 0) { if let words = linkWords { LinkLine(words: words) } }
        .chatBar(title: page?.title ?? "", project: page?.project ?? "", mark: page?.mark.kind)
        .onScrollGeometryChange(for: ScrollGeometry.self) { $0 } action: { _, now in drawn.place = now }
        .task { trouble = await model.open(thread) }
        .task(id: page == nil) {
            // By then it has settled, so a chat that stays empty shows as one.
            try? await Task.sleep(for: .seconds(1))
            if !Task.isCancelled { drawn.tell(thread, page: page) }
        }
        .onDisappear { model.close(thread) }
    }

    private var linkWords: String? {
        switch model.home.link {
        case .connected, .unpaired: nil
        case .connecting: "Reconnecting…"
        case .away: "Can't reach your PC"
        }
    }

    /// Asked for once for each place the page starts at, and again when the PC is back.
    private struct Older: Equatable {
        let from: UInt32
        let current: Bool
    }
}

/// What of a chat got as far as the screen, for the log.
private final class Drawn {
    var rows = 0
    var place: ScrollGeometry?

    func tell(_ thread: String, page: ChatPage?) {
        guard let page else { return logLine("chat", "nothing to draw of \(thread)", .warn) }
        let place = place.map {
            "height \(Int($0.contentSize.height)), from \(Int($0.contentOffset.y)), screen \(Int($0.containerSize.height))"
        }
        let text = "drew \(rows) of \(page.rows.count) rows of \(thread), \(place ?? "not laid out")"
        logLine("chat", text, rows == 0 ? .warn : .info)
    }
}

private struct LinkLine: View {
    let words: String

    var body: some View {
        Text(words)
            .type(13.5, .medium)
            .foregroundStyle(Color.text2)
            .padding(.horizontal, 14)
            .frame(height: 30)
            .background(Color.raised, in: .capsule)
            .overlay(Capsule().strokeBorder(Color.hair2))
            .padding(.vertical, 6)
            .transition(.opacity)
    }
}

extension View {
    /// The chat's title at the left, beside the system's own back button so that its swipe keeps working.
    func chatBar(title: String, project: String, mark: StatusMark.Kind?) -> some View {
        navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    VStack(alignment: .leading, spacing: 0) {
                        Text(title).type(17, .semibold)
                        Text(project).type(13.5).foregroundStyle(Color.text3)
                    }
                    .lineLimit(1)
                    .frame(maxWidth: 250, alignment: .leading)
                    .fixedSize()
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isHeader)
                }
                .sharedBackgroundVisibility(.hidden)
                ToolbarItem(placement: .topBarTrailing) {
                    if let mark { StatusMark(kind: mark) }
                }
                .sharedBackgroundVisibility(.hidden)
            }
    }
}

private struct RowView: View {
    let row: Row

    var body: some View {
        switch row.body {
        case .you(let text, let pictures, let files, let queued):
            YouRow(text: text, pictures: Int(pictures), files: files, queued: queued)
        case .reply(let text, _): MarkdownText(text: text)
        case .steps(let steps): StepsRow(title: row.title, steps: steps)
        case .ask(let ask): AskCard(ask: ask)
        case .notice(let text, let error):
            Text(text).type(15).foregroundStyle(error ? Color.failed : .text3)
        case .unknown: Text(row.title).type(15).foregroundStyle(Color.text3)
        }
    }
}

private struct YouRow: View {
    let text: String
    let pictures: Int
    let files: [String]
    let queued: Bool

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            if !text.isEmpty {
                Text(text)
                    .type(16)
                    .foregroundStyle(Color.text1)
                    .textSelection(.enabled)
                    .padding(.horizontal, 15)
                    .padding(.vertical, 10)
                    .background(Color.raised, in: .rect(cornerRadius: 20, style: .continuous))
            }
            ForEach(Array(files.enumerated()), id: \.offset) { _, file in
                Label(String(file.split(whereSeparator: { "/\\".contains($0) }).last ?? ""), systemImage: "doc")
            }
            if pictures > 0 { Label(pictures == 1 ? "1 picture" : "\(pictures) pictures", systemImage: "photo") }
            if queued { Text("Waiting for its turn") }
        }
        .type(14)
        .foregroundStyle(Color.text3)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.leading, 60)
    }
}

private struct StepsRow: View {
    let title: String
    let steps: [Step]
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.glide) { open.toggle() } } label: {
                HStack(spacing: 9) {
                    Image(systemName: "terminal").type(13).frame(width: 17)
                    Text(title).lineLimit(2).multilineTextAlignment(.leading)
                    Image(systemName: "chevron.right").type(11, .semibold)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .frame(minHeight: 28)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "Open" : "Closed")
            if open {
                VStack(alignment: .leading, spacing: 9) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(step.title).foregroundStyle(step.state == .failed ? Color.failed : .text2)
                            if let detail = step.detail {
                                Text(detail).type(13, .regular, .monospaced).lineLimit(3)
                            }
                        }
                    }
                }
                .padding(.leading, 26)
                .transition(.opacity)
            }
        }
        .type(15)
        .foregroundStyle(Color.text3)
    }
}
