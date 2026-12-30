import FeresaLink
import SwiftUI

/// The chat of a session.
struct ChatScreen: View {
    let thread: String
    /// Off while another of the session's places is over it.
    let shown: Bool
    @Binding var barFolded: Bool
    /// Counts up when the owner asks for the end.
    let toEndAsked: Int
    @Environment(Model.self) private var model
    @State private var trouble: String?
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
        let list = ScrollView {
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
        dressed(list, page)
    }

    /// The list with what stands around it.
    private func dressed(_ list: some View, _ page: ChatPage?) -> some View {
        list
        .foldsBar($barFolded)
        // What comes while the owner is elsewhere is not read.
        .onChange(of: atEnd && shown) { _, now in model.follows(thread, atEnd: now) }
        .onChange(of: toEndAsked) { toNewest() }
        .onChange(of: model.waiting[thread]?.count ?? 0) { was, now in if now > was { toNewest() } }
        .background(Color.page)
        .fadesUnderTitle()
        .overlay(alignment: .bottom) {
            if scrolledUp {
                Button { toNewest() } label: { Icon(.down, size: 22, label: "Newest message") }
                    .buttonStyle(RoundButton())
                    .padding(.bottom, 8)
                    .offset(y: barFolded ? Bar.height + Bar.gap : 0)
                    .transition(.scale(scale: 0.6).combined(with: .opacity))
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let page { MessageBox(thread: thread, about: page.about) }
        }
        .safeAreaInset(edge: .top, spacing: 0) { if let words = linkWords { LinkLine(words: words) } }
        .sheet(item: $rewinding) { RewindPage(thread: thread, row: $0.row) }
        .alert("Start from the branch's last commit?", isPresented: asksToFork, presenting: forkFrom) { item in
            Button("Fork to a new session") { fork(item, newSession: true) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("The files as they were at this reply can't be had any more.")
        }
        // They would stand over the cover.
        .onChange(of: model.lock.covers) { _, covers in
            if covers { (rewinding, forkFrom) = (nil, nil) }
        }
        #if DEBUG
        .onAppear {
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
