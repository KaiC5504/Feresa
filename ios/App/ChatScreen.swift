import FeresaLink
import SwiftUI

struct ChatScreen: View {
    let thread: String
    @Environment(Model.self) private var model
    @State private var trouble: String?
    /// The first row drawn. Those above it join a few at a time as the reader nears the top.
    @State private var top: String?
    @State private var place = ScrollPosition()
    @State private var nearTop = false
    /// Until the reader scrolls up from there.
    @State private var atEnd = true
    /// How far the reader's place is from the end, which stays right when rows above come or go.
    @State private var toEnd: CGFloat = 0
    @State private var changedAbove = false
    private static let atOnce = 20

    var body: some View {
        let page = model.chat(thread)
        let rows = page?.rows ?? []
        // A page the PC sent anew can start below the row that was first here.
        let start = rows.firstIndex { $0.id == top } ?? (atEnd ? max(0, rows.count - Self.atOnce) : 0)
        ScrollView {
            if let page {
                // Not a lazy stack: that one guesses the heights above and can stand where nothing is drawn.
                VStack(alignment: .leading, spacing: 16) {
                    if start > 0 || page.firstItem > 0 { ProgressView().frame(maxWidth: .infinity).id("older") }
                    ForEach(rows[start...], id: \.id) { RowView(row: $0).equatable() }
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
        .scrollPosition($place)
        .onScrollGeometryChange(for: Seen.self) {
            Seen(offset: $0.contentOffset.y, height: $0.contentSize.height, shown: $0.visibleRect.maxY)
        } action: { was, now in
            if changedAbove, now.height != was.height {
                changedAbove = false
                // Left alone, a page that got shorter would leave the reader past its end, where nothing is drawn.
                let same = max(0, now.height - toEnd)
                if abs(now.offset - same) > 1 {
                    nearTop = false
                    return place.scrollTo(y: same)
                }
            }
            toEnd = now.height - now.offset
            if now.height - now.shown < 40 {
                atEnd = true
            } else if now.height == was.height, now.offset < was.offset {
                atEnd = false
            } else if atEnd {
                // The page changed before it had come to its end, or grew faster than it follows.
                place.scrollTo(edge: .bottom)
            }
            nearTop = now.offset < 1_000
        }
        .onChange(of: rows.isEmpty ? nil : rows[start].id, initial: true) { was, first in
            top = first
            changedAbove = was != nil && was != first && !atEnd
        }
        .task(id: Above(start: top, from: page?.firstItem ?? 0, wanted: nearTop, current: model.home.current)) {
            guard nearTop, let page else { return }
            if start > 0 {
                top = rows[max(0, start - Self.atOnce)].id
            } else if page.firstItem > 0 {
                await model.older(thread)
            }
        }
        .background(Color.page)
        .safeAreaInset(edge: .top, spacing: 0) { if let words = linkWords { LinkLine(words: words) } }
        .chatBar(title: page?.title ?? "", project: page?.project ?? "", mark: page?.mark.kind)
        .task { trouble = await model.open(thread) }
        .onDisappear { model.close(thread) }
    }

    private var linkWords: String? {
        switch model.home.link {
        case .connected, .unpaired: nil
        case .connecting: "Reconnecting…"
        case .away: "Can't reach your PC"
        }
    }

    private struct Seen: Equatable {
        let offset: CGFloat
        let height: CGFloat
        let shown: CGFloat
    }

    /// Rows above are drawn or asked for once for each place the page starts at, and again when the PC is back.
    private struct Above: Equatable {
        let start: String?
        let from: UInt32
        let wanted: Bool
        let current: Bool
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

private struct RowView: View, Equatable {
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
