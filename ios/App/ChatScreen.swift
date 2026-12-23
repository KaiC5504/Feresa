import FeresaLink
import SwiftUI

struct ChatScreen: View {
    let thread: String
    @Environment(Model.self) private var model
    @State private var trouble: String?
    @State private var sheet = false
    @State private var scrolledUp = false
    @State private var drawn = Drawn()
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
                    ForEach(rows[start...], id: \.id) { row in
                        RowView(row: row, thread: thread).equatable().onAppear { drawn.rows += 1 }
                    }
                    if page.about?.canRetry == true { RetryButton(thread: thread) }
                    ForEach(model.waiting[thread] ?? [], id: \.sendId) { WaitingRow(message: $0, thread: thread) }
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
        .onScrollGeometryChange(for: Seen.self) { Seen($0) } action: { was, now in
            if changedAbove, now.height != was.height {
                changedAbove = false
                // Left alone, a page that got shorter would leave the reader past its end, where nothing is drawn.
                let same = max(now.top, now.height - toEnd)
                if abs(now.offset - same) > 1 {
                    nearTop = false
                    return place.scrollTo(y: same)
                }
            }
            toEnd = now.height - now.offset
            if scrolledUp != (now.below > 500) { withAnimation(.pop) { scrolledUp.toggle() } }
            let resized = now.height != was.height || now.room != was.room
            if atEnd, resized, now.below > 1 {
                // The page came, grew or lost room at the bottom before it had settled at its end.
                place.scrollTo(y: now.offset + now.below)
            } else if now.below < 40 {
                atEnd = true
            } else if !resized, now.offset < was.offset {
                atEnd = false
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
        .onChange(of: model.waiting[thread]?.count ?? 0) { was, now in if now > was { toNewest() } }
        .background(Color.page)
        .fadesUnderTitle()
        .overlay(alignment: .bottom) {
            if scrolledUp {
                Button("Newest message", systemImage: "arrow.down") { toNewest() }
                    .labelStyle(.iconOnly)
                    .buttonStyle(RoundButton())
                    .padding(.bottom, 8)
                    .transition(.scale(scale: 0.6).combined(with: .opacity))
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let page { MessageBox(thread: thread, canStop: page.about?.canStop ?? false) }
        }
        .safeAreaInset(edge: .top, spacing: 0) { if let words = linkWords { LinkLine(words: words) } }
        .chatBar(title: page?.title ?? "", project: page?.project ?? "", mark: page?.mark.kind, open: page?.about == nil ? nil : { sheet = true })
        .sheet(isPresented: $sheet) { ChatSheet(thread: thread) }
        // It would stand over the cover.
        .onChange(of: model.lock.covers) { _, covers in if covers { sheet = false } }
        #if DEBUG
        .onAppear { sheet = DemoScreen.asked == .sheet || DemoScreen.asked == .diff }
        #endif
        .onScrollGeometryChange(for: ScrollGeometry.self) { $0 } action: { _, now in drawn.place = now }
        .task { trouble = await model.open(thread) }
        .task(id: page == nil) {
            // By then it has settled, so a chat that stays empty shows as one.
            try? await Task.sleep(for: .seconds(1))
            if !Task.isCancelled { drawn.tell(thread, page: page) }
        }
        .onDisappear { model.close(thread) }
    }

    private func toNewest() {
        atEnd = true
        withAnimation(.glide) { place.scrollTo(edge: .bottom) }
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
        /// The offset at which the content begins.
        let top: CGFloat
        /// The height of the page that nothing covers.
        let room: CGFloat
        /// How much of the content is still further down.
        let below: CGFloat

        init(_ page: ScrollGeometry) {
            offset = page.contentOffset.y
            height = page.contentSize.height
            top = -page.contentInsets.top
            // Already without what the insets cover, unlike the offset, which starts above the content.
            room = page.containerSize.height
            below = height - room - (offset - top)
        }
    }

    /// Rows above are drawn or asked for once for each place the page starts at, and again when the PC is back.
    private struct Above: Equatable {
        let start: String?
        let from: UInt32
        let wanted: Bool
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
    func chatBar(title: String, project: String, mark: StatusMark.Kind?, open: (() -> Void)? = nil) -> some View {
        navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button { open?() } label: {
                        VStack(alignment: .leading, spacing: 0) {
                            HStack(spacing: 5) {
                                Text(title).type(17, .semibold)
                                if open != nil {
                                    Image(systemName: "chevron.down").type(11, .semibold).foregroundStyle(Color.text3)
                                }
                            }
                            Text(project).type(13.5).foregroundStyle(Color.text3)
                        }
                        .lineLimit(1)
                        .frame(maxWidth: 250, alignment: .leading)
                        .fixedSize()
                        .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .allowsHitTesting(open != nil)
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(open == nil ? .isHeader : [.isHeader, .isButton])
                    .accessibilityHint(open == nil ? "" : "Steps, changed files and settings")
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
    let thread: String
    @Environment(Model.self) private var model

    static func == (one: Self, other: Self) -> Bool { one.row == other.row && one.thread == other.thread }

    var body: some View {
        switch row.body {
        case .you(let text, let pictures, let pictureIds, let files, let queued):
            YouRow(
                text: text, pictures: Int(pictures), links: pictureIds.map { PictureLink(thread: thread, id: $0) },
                files: files, queued: queued, sendNow: { sendNow() })
        case .reply(let text, _): MarkdownText(text: text)
        case .steps(let steps): StepsRow(title: row.title, steps: steps)
        case .ask(let ask):
            if let answers = ask.answerLine { AnsweredRow(ask: ask, answers: answers) } else { AskCard(ask: ask) }
        case .notice(let text, let error):
            Text(text).type(15).foregroundStyle(error ? Color.failed : .text3)
        case .card(let card): PcCardView(card: card)
        case .unknown: Text(row.title).type(15).foregroundStyle(Color.text3)
        }
    }

    private func sendNow() {
        Task { await model.act(thread) { try await $0.sendNow(threadId: thread, itemId: row.id) } }
    }
}

/// A question that has its answer, as one line that opens to the whole of it.
private struct AnsweredRow: View {
    let ask: Ask
    let answers: String
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.glide) { open.toggle() } } label: {
                HStack(spacing: 9) {
                    Image(systemName: "questionmark.bubble").type(13).frame(width: 17)
                    Text(answers).lineLimit(1)
                    Image(systemName: "chevron.right").type(11, .semibold)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .frame(minHeight: 28)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "Open" : "Closed")
            if open { AskCard(ask: ask).foregroundStyle(Color.text1).transition(.opacity) }
        }
        .type(15)
        .foregroundStyle(Color.text3)
    }
}

private extension Ask {
    /// Each question's topic and what was answered, once it is.
    var answerLine: String? {
        guard case .question(let prompts, let answers?) = kind, state != .pending, state != .expired else { return nil }
        return zip(prompts, answers).map { prompt, given in
            let topic = prompt.header.isEmpty ? prompt.question : prompt.header
            return "\(topic): \(given.joined(separator: ", "))"
        }
        .joined(separator: " · ")
    }
}

private struct RetryButton: View {
    let thread: String
    @Environment(Model.self) private var model
    @State private var going = false

    var body: some View {
        Button(going ? "Retrying…" : "Retry") {
            going = true
            Task {
                await model.act(thread) { try await $0.retry(threadId: thread) }
                going = false
            }
        }
        .buttonStyle(PillButton())
        .frame(width: 130)
        .disabled(going || model.away)
    }
}

private struct YouRow: View {
    let text: String
    let pictures: Int
    let links: [PictureLink]
    let files: [String]
    let queued: Bool
    let sendNow: () -> Void
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            if !links.isEmpty { PictureLines(links: links) }
            if !text.isEmpty { Bubble(text: text) }
            ForEach(Array(files.enumerated()), id: \.offset) { _, file in
                Label(String(file.split(whereSeparator: { "/\\".contains($0) }).last ?? ""), systemImage: "doc")
            }
            // A PC with an older Feresa tells only how many there are.
            if links.isEmpty, pictures > 0 { Label(pictures == 1 ? "1 picture" : "\(pictures) pictures", systemImage: "photo") }
            if queued {
                Text("Waiting for its turn")
                Button("Send now", action: sendNow).buttonStyle(LineButton()).disabled(model.away)
            }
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
