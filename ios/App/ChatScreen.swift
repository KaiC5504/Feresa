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
    /// The page also moves by itself, as when the title and the message box take their room.
    @State private var scrolling = false
    /// How far the reader's place is from the end, which stays right when rows above come or go.
    @State private var toEnd: CGFloat = 0
    @State private var changedAbove = false
    @State private var folding = Folding()
    /// Until the chat stands where it opens: at the first answer that is new, or at its end.
    @State private var opening = true
    @State private var newAt: Spot?
    /// Where it was told to open, held for a moment: a page still coming in can take the chat back to its end.
    @State private var landing: CGFloat?
    @State private var room: CGFloat = 0
    /// How tall the chat was when it last stood at its end.
    @State private var settled: CGFloat = 0
    @State private var rewinding: RewindFrom?
    @State private var forking = false
    /// The reply whose fork would start from other files than those of its time.
    @State private var forkFrom: String?
    private static let atOnce = 20

    var body: some View {
        let page = model.chat(thread)
        let drawing = page.map { folding.draw($0, atEnd: atEnd) }
        let lines = drawing?.lines ?? []
        let firstNew = opening ? lines.firstIndex(where: \.isNew) : nil
        let newID = firstNew.map { lines[$0].id }
        // A page the PC sent anew can start below the line that was first here.
        let last = lines.firstIndex { $0.id == top } ?? (atEnd ? max(0, lines.count - Self.atOnce) : 0)
        let start = min(last, max(0, (firstNew ?? lines.count) - 2))
        ScrollView {
            if let page, let drawing {
                // Not a lazy stack: that one guesses the heights above and can stand where nothing is drawn.
                VStack(alignment: .leading, spacing: 16) {
                    if start > 0 || page.firstItem > 0 { ProgressView().frame(maxWidth: .infinity).id("older") }
                    ForEach(lines[start...], id: \.id) { line in
                        LineView(
                            line: line, thread: thread, can: Can(page.about, away: model.isAway(thread)),
                            toggle: { toggle(line.id) }, turnBack: turnBack
                        )
                        .equatable()
                        .onAppear { drawn.rows += 1 }
                        .onGeometryChange(for: Spot?.self) { [isFirst = line.id == newID] in
                            isFirst ? Spot($0) : nil
                        } action: { if let spot = $0 { newAt = spot } }
                    }
                    if page.about?.canRetry == true { RetryButton(thread: thread) }
                    ForEach(model.waiting[thread] ?? [], id: \.sendId) { WaitingRow(message: $0) }
                    if let compacting = page.about?.compacting {
                        CompactingCard(compacting: compacting)
                    } else if let wait = drawing.wait {
                        WaitLine(wait: wait, atOnce: wait.sentMs != nil || wait.after == folding.firstWait)
                            .id("wait " + wait.after)
                    }
                }
                .padding(.horizontal, 18)
                .padding(.vertical, 12)
                .coordinateSpace(.named("lines"))
            } else {
                Text(trouble ?? (model.isAway(thread) ? "Can't reach \(model.pc(of: thread)), and this chat is not saved on your iPhone." : "Opening…"))
                    .foregroundStyle(Color.text2)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.init(top: 180, leading: 40, bottom: 0, trailing: 40))
            }
        }
        .defaultScrollAnchor(page == nil ? .top : .bottom)
        .scrollPosition($place)
        .onScrollPhaseChange { _, now in
            scrolling = now != .idle
            if scrolling { landing = nil }
        }
        .onScrollGeometryChange(for: Seen.self) { Seen($0) } action: { was, now in
            if changedAbove, now.height != was.height {
                changedAbove = false
                landing = nil
                // Left alone, a page that got shorter would leave the reader past its end, where nothing is drawn.
                let same = max(now.top, now.height - toEnd)
                if abs(now.offset - same) > 1 {
                    nearTop = false
                    return place.scrollTo(y: same - now.top)
                }
            }
            toEnd = now.height - now.offset
            if let at = landing {
                // The same place again would change nothing for the scroll view.
                if abs(now.offset - now.top - at) > 1 {
                    let again = place.y == at ? at + 0.5 : at
                    place.scrollTo(y: again)
                }
                return
            }
            if scrolledUp != (now.below > 500) { withAnimation(.pop) { scrolledUp.toggle() } }
            let resized = now.height != was.height || now.room != was.room
            if atEnd, resized || !scrolling, now.below > 1 {
                // The page came, grew or lost room at the bottom before it had settled at its end.
                // Unlike the offset, this counts from below the title.
                place.scrollTo(y: now.offset + now.below - now.top)
            } else if now.below < 40 {
                atEnd = true
            } else if scrolling, !resized, now.offset < was.offset {
                atEnd = false
            }
            nearTop = now.offset < 1_000 && !(atEnd && now.below > 40)
            if opening {
                room = now.room
                if now.below <= 1 { settled = now.height }
                if scrolling { opening = false }
            }
        }
        .onChange(of: Opening(isTold: page?.read != nil, hasNew: newID != nil, at: newAt, settled: settled)) { _, now in
            // Told to move before it stands at the end of this page, the scroll view goes to the end after all.
            guard opening, now.isTold, !now.hasNew || now.at.map({ abs($0.y + $0.toEnd - now.settled) < 2 }) == true
            else { return }
            opening = false
            if let at = now.at, at.toEnd > room {
                atEnd = false
                let y = max(0, at.y - 70)
                landing = y
                place.scrollTo(y: y)
            }
        }
        .task(id: landing) {
            guard landing != nil else { return }
            try? await Task.sleep(for: .seconds(1))
            if !Task.isCancelled { landing = nil }
        }
        .onChange(of: lines.isEmpty ? nil : lines[start].id, initial: true) { was, first in
            top = first
            changedAbove = was != nil && was != first && !atEnd
        }
        .task(id: Above(start: top, from: page?.firstItem ?? 0, wanted: nearTop, current: model.isCurrent(thread))) {
            guard nearTop, let page else { return }
            if start > 0 {
                top = lines[max(0, start - Self.atOnce)].id
            } else if page.firstItem > 0 {
                await model.older(thread)
            }
        }
        .onChange(of: atEnd) { _, now in model.follows(thread, atEnd: now) }
        .onChange(of: model.waiting[thread]?.count ?? 0) { was, now in if now > was { toNewest() } }
        .background(Color.page)
        .fadesUnderTitle()
        .overlay(alignment: .bottom) {
            if scrolledUp {
                Button { toNewest() } label: { Icon(.down, size: 22, label: "Newest message") }
                    .buttonStyle(RoundButton())
                    .padding(.bottom, 8)
                    .transition(.scale(scale: 0.6).combined(with: .opacity))
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let page { MessageBox(thread: thread, about: page.about) }
        }
        .safeAreaInset(edge: .top, spacing: 0) { if let words = linkWords { LinkLine(words: words) } }
        .chatBar(title: page?.title ?? "", project: model.place(page?.project ?? "", of: thread), mark: page?.mark.kind, open: page?.about == nil ? nil : { sheet = true })
        .sheet(isPresented: $sheet) { ChatSheet(thread: thread) }
        .sheet(item: $rewinding) { RewindPage(thread: thread, row: $0.row) }
        .alert("Start from the branch's last commit?", isPresented: asksToFork, presenting: forkFrom) { item in
            Button("Fork to a new session") { fork(item, newSession: true) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("The files as they were at this reply can't be had any more.")
        }
        // They would stand over the cover.
        .onChange(of: model.lock.covers) { _, covers in
            if covers { (sheet, rewinding, forkFrom) = (false, nil, nil) }
        }
        #if DEBUG
        .onAppear {
            sheet = DemoScreen.asked == .sheet || DemoScreen.asked == .diff
            if DemoScreen.asked == .rewind { rewinding = page?.rows.last(where: \.isMessage).map(RewindFrom.init) }
        }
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

    /// The line stays under the finger, and what it opens comes below it.
    private func toggle(_ turn: String) {
        atEnd = false
        landing = nil
        withAnimation(.glide) { folding.toggle(turn) }
    }

    private func turnBack(_ row: Row, _ way: TurnBack) {
        switch way {
        case .rewind: rewinding = RewindFrom(row: row)
        case .fork: fork(row.id, newSession: false)
        case .forkSession:
            if forking { return }
            forking = true
            Task {
                let files = await model.forkCheck(thread, row.id)
                forking = false
                if files == true { fork(row.id, newSession: true) } else if files == false { forkFrom = row.id }
            }
        }
    }

    private func fork(_ item: String, newSession: Bool) {
        if forking { return }
        forking = true
        Task {
            await model.fork(thread, item, newSession: newSession)
            forking = false
        }
    }

    private var asksToFork: Binding<Bool> {
        Binding { forkFrom != nil } set: { if !$0 { forkFrom = nil } }
    }

    private func toNewest() {
        opening = false
        landing = nil
        atEnd = true
        withAnimation(.glide) { place.scrollTo(edge: .bottom) }
    }

    private var linkWords: String? {
        switch model.device(of: thread)?.link ?? model.home.link {
        case .connected, .unpaired: forking ? "Forking…" : nil
        case .connecting: "Reconnecting…"
        case .away: "Can't reach \(model.pc(of: thread))"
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

    /// Where the first new answer begins.
    private nonisolated struct Spot: Equatable {
        let y: CGFloat
        /// How much of the chat comes from there on.
        let toEnd: CGFloat

        init(_ line: GeometryProxy) {
            y = line.frame(in: .named("lines")).minY
            toEnd = line.bounds(of: .named("lines"))?.maxY ?? 0
        }
    }

    private struct Opening: Equatable {
        /// The PC's page is here, which tells what was read.
        let isTold: Bool
        let hasNew: Bool
        let at: Spot?
        let settled: CGFloat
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

/// A chat's page as its lines, folded as the reader left it.
@Observable private final class Folding {
    private(set) var toggles = 0
    @ObservationIgnored private var reader = Reader(open: [], held: [], lined: [])
    @ObservationIgnored private var last: (page: ChatPage, toggles: Int, drawn: DrawnChat)?
    /// What was already waited for as the chat opened.
    @ObservationIgnored private(set) var firstWait: String?

    func draw(_ page: ChatPage, atEnd: Bool) -> DrawnChat {
        if let last, last.toggles == toggles, last.page == page { return last.drawn }
        // At the end nothing they look at folds away.
        if atEnd { reader.held = [] }
        var drawn = drawnChat(page: page, reader: reader)
        if let live = last?.drawn.live, live != drawn.live, !atEnd, !reader.open.contains(live) {
            // It would fold under the reader who is still among its steps.
            reader.open.append(live)
            drawn = drawnChat(page: page, reader: reader)
        }
        if last == nil { firstWait = drawn.wait?.after }
        for case .row(let row, let mark?, _) in drawn.lines {
            if !reader.lined.contains(row.id) { reader.lined.append(row.id) }
            if mark.isNew, !reader.held.contains(row.id) { reader.held.append(row.id) }
        }
        last = (page, toggles, drawn)
        return drawn
    }

    func toggle(_ turn: String) {
        if let at = reader.open.firstIndex(of: turn) { reader.open.remove(at: at) } else { reader.open.append(turn) }
        toggles += 1
    }
}

private extension Line {
    var id: String {
        switch self {
        case .turn(let id, _): id
        case .row(let row, _, _): row.id
        }
    }

    var isNew: Bool {
        if case .row(_, let mark?, _) = self { mark.isNew } else { false }
    }
}

private extension Row {
    var isMessage: Bool { if case .you = body { true } else { false } }
}

private enum TurnBack { case rewind, fork, forkSession }

/// What a press and hold on a message or a reply can offer now.
private struct Can: Equatable {
    var rewind = false, fork = false, forkSession = false

    init(_ about: About?, away: Bool) {
        guard let about, !away else { return }
        (rewind, fork, forkSession) = (about.canRewind, about.canFork, about.canForkSession)
    }
}

private struct LineView: View, Equatable {
    let line: Line
    let thread: String
    let can: Can
    let toggle: () -> Void
    let turnBack: (Row, TurnBack) -> Void

    static func == (one: Self, other: Self) -> Bool {
        one.line == other.line && one.thread == other.thread && one.can == other.can
    }

    var body: some View {
        switch line {
        case .turn(_, let turn): TurnLine(turn: turn, toggle: toggle)
        case .row(let row, let mark, let canFork):
            VStack(alignment: .leading, spacing: 14) {
                if let mark { AnswerLine(id: row.id, mark: mark) }
                RowView(row: row, thread: thread, can: can, canFork: canFork, turnBack: { turnBack(row, $0) })
            }
        }
    }
}

private struct RowView: View {
    let row: Row
    let thread: String
    let can: Can
    /// The reply is one another chat can go on from.
    let canFork: Bool
    let turnBack: (TurnBack) -> Void
    @Environment(Model.self) private var model

    var body: some View {
        switch row.body {
        case .you(let text, let pictures, let pictureIds, let files, let queued, _):
            YouRow(
                text: text, pictures: Int(pictures), links: pictureIds.map { PictureLink(thread: thread, id: $0) },
                files: files, queued: queued, isNext: model.sentNow[thread]?.contains(row.id) ?? false,
                away: model.isAway(thread), sendNow: { Task { await model.sendNow(row.id, in: thread) } },
                rewind: can.rewind && !queued ? { turnBack(.rewind) } : nil)
        case .reply(let text, _, _):
            MarkdownText(text: text) {
                if canFork, can.fork {
                    MenuLine("Fork to a new chat", "Same session, same files", .chat) { turnBack(.fork) }
                    if can.forkSession {
                        MenuLine("Fork to a new session", "A worktree of its own", .branch) {
                            turnBack(.forkSession)
                        }
                    }
                }
            }
        case .steps(let steps): StepsRow(title: row.title, steps: steps)
        case .ask(let ask):
            if let answers = ask.answerLine { AnsweredRow(ask: ask, answers: answers) } else { AskCard(ask: ask) }
        case .notice(_, _, .compaction, let compacted?):
            Label(compactedWords(compacted: compacted), icon: .fold, size: 18)
                .type(15).monospacedDigit().foregroundStyle(Color.text3)
        case .notice(let text, let error, _, _):
            Text(text).type(15).foregroundStyle(error ? Color.failed : .text3)
        case .card(let card): PcCardView(card: card)
        case .unknown: Text(row.title).type(15).foregroundStyle(Color.text3)
        }
    }
}

private struct MenuLine: View {
    let title: String
    let detail: String
    let icon: IconName
    let action: () -> Void

    init(_ title: String, _ detail: String, _ icon: IconName, action: @escaping () -> Void) {
        (self.title, self.detail, self.icon, self.action) = (title, detail, icon, action)
    }

    var body: some View {
        Button(action: action) {
            Text(title)
            Text(detail)
            Image(menu: icon)
        }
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
                    Icon(.question, size: 17)
                    Text(answers).lineLimit(1)
                    Icon(.chevron, size: 16)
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
        .disabled(going || model.isAway(thread))
    }
}

private struct YouRow: View {
    let text: String
    let pictures: Int
    let links: [PictureLink]
    let files: [String]
    let queued: Bool
    /// The agent has it already, and reads it after its next step.
    let isNext: Bool
    /// Its device can't be reached.
    let away: Bool
    let sendNow: () -> Void
    let rewind: (() -> Void)?

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            if !links.isEmpty { PictureLines(links: links).contextMenu { rewindButton } }
            if !text.isEmpty { Bubble(text: text) { rewindButton } }
            ForEach(Array(files.enumerated()), id: \.offset) { _, file in
                Label(String(file.split(whereSeparator: { "/\\".contains($0) }).last ?? ""), icon: .file, size: 17)
                    .contextMenu { rewindButton }
            }
            // A PC with an older Feresa tells only how many there are.
            if links.isEmpty, pictures > 0 { Label(pictures == 1 ? "1 picture" : "\(pictures) pictures", icon: .image, size: 17) }
            if queued {
                Text(isNext ? "Claude reads this next" : "Waiting for its turn")
                if !isNext { Button("Send now", action: sendNow).buttonStyle(LineButton()).disabled(away) }
            }
        }
        .type(14)
        .foregroundStyle(Color.text3)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.leading, 60)
    }

    @ViewBuilder private var rewindButton: some View {
        if let rewind { Button("Rewind…", menu: .rewind) { rewind() } }
    }
}

private struct StepsRow: View {
    let title: String
    let steps: [Step]
    @State private var open = false

    /// The first thing it counts, by the words `rows.rs` on the PC begins with: a row says no kind.
    private var icon: IconName {
        let kinds: [(String, IconName)] = [
            ("Read ", .file), ("Edited ", .edit), ("Searched ", .find), ("Looked at ", .web), ("Posted ", .dot),
            ("Changed ", .edit), ("Used the browser", .web), ("Used ", title.contains("MCP tool") ? .plug : .tool),
            ("Messaged ", .send), ("Started ", .agents), ("Updated the plan", .check), ("Thought", .bulb), ("Thinking", .bulb),
        ]
        return kinds.first { title.hasPrefix($0.0) }?.1 ?? .terminal
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.glide) { open.toggle() } } label: {
                HStack(spacing: 9) {
                    Icon(icon, size: 17)
                    Text(title).lineLimit(2).multilineTextAlignment(.leading)
                    Icon(.chevron, size: 16)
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
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text(step.title).foregroundStyle(step.state == .failed ? Color.failed : .text2)
                                if step.state == .held { Text("Held").type(13.5) }
                                if step.state == .background { Text("Still running").type(13.5) }
                            }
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
