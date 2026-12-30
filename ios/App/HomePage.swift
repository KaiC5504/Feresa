import FeresaLink
import SwiftUI

/// Sorted by what wants the owner. One flat list, so a session that changes group moves there.
struct HomePage: View {
    @Environment(Model.self) private var model
    @State private var allQuiet = false
    /// The sections whose titles have scrolled up to the bar.
    @State private var passed: Set<String> = []
    private static let quietShown = 8
    private static let counted = ["Waiting to send", "Working"]

    private enum Entry: Identifiable {
        case title(String, count: Int)
        case project(String)
        case session(HomeSession)
        case waiting(WaitingMessage)
        case fold(hidden: Int)

        var id: String {
            switch self {
            case .title(let text, _): "title " + text
            case .project(let name): "project " + name
            case .session(let session): session.sessionId
            case .waiting(let message): "waiting " + message.sendId
            case .fold: "fold"
            }
        }
    }

    private var entries: [Entry] {
        let groups: [(FeresaLink.Group, String)] = [
            (.needsYou, "Needs you"), (.working, "Working"), (.unread, "Since you last looked"), (.quiet, "Quiet"),
        ]
        let waiting = model.home.waiting
        let left = waiting.isEmpty ? [] : [.title("Waiting to send", count: waiting.count)] + waiting.map(Entry.waiting)
        return left + groups.flatMap { group, title -> [Entry] in
            let sessions = model.home.sessions.filter { $0.group == group }
            if sessions.isEmpty { return [] }
            let rows = group == .quiet ? quiet(sessions) : sessions.map(Entry.session)
            return [.title(title, count: sessions.count)] + rows
        }
    }

    /// The newest ones under their projects, the project of the newest first.
    private func quiet(_ sessions: [HomeSession]) -> [Entry] {
        let shown = allQuiet ? sessions : Array(sessions.prefix(Self.quietShown))
        var projects: [String] = []
        for session in shown where !projects.contains(session.project) { projects.append(session.project) }
        let rows = projects.flatMap { name -> [Entry] in
            [.project(name)] + shown.filter { $0.project == name }.map(Entry.session)
        }
        return sessions.count > Self.quietShown ? rows + [.fold(hidden: sessions.count - shown.count)] : rows
    }

    var body: some View {
        let entries = entries
        let titles = entries.compactMap { if case .title(let text, _) = $0 { text } else { nil } }
        // With nothing above it, the first title is the bar's from the start.
        let first = model.away ? nil : titles.first
        let current = titles.last { passed.contains($0) } ?? first
        VStack(spacing: 0) {
            header
            NotifyLine()
            list(entries, first: first)
                .mask {
                    VStack(spacing: 0) {
                        Color.clear.frame(height: current == nil ? 0 : 28)
                        LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom)
                            .frame(height: current == nil ? 8 : 16)
                        Color.black
                    }
                    .ignoresSafeArea(edges: .bottom)
                }
                .overlay(alignment: .topLeading) {
                    if let current {
                        SectionBar(titles: titles, current: current, count: count(current, in: entries))
                            .padding(.init(top: SectionBar.top, leading: 20, bottom: 0, trailing: 20))
                            .transition(.opacity)
                    }
                }
                .animation(.glide, value: current == nil)
        }
        .background(alignment: .top) { Sky().padding(.top, -62) }
        .background(Color.page)
        .toolbar(.hidden, for: .navigationBar)
    }

    private func count(_ title: String, in entries: [Entry]) -> Int {
        for case .title(title, let count) in entries where Self.counted.contains(title) { return count }
        return 0
    }

    private func list(_ entries: [Entry], first: String?) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if model.away { AwayCard().transition(.scale(scale: 0.86).combined(with: .opacity)) }
                if entries.isEmpty { nothing }
                ForEach(entries) { entry in
                    switch entry {
                    case .title(let text, let count):
                        SectionTitle(text: text, count: Self.counted.contains(text) ? count : 0)
                            .visualEffect { title, place in
                                title.opacity((place.frame(in: .named("list")).minY - 18) / 22)
                            }
                            .opacity(text == first ? 0 : 1)
                            .onGeometryChange(for: Bool.self) { $0.frame(in: .named("list")).minY < 22 } action: { up in
                                if up { passed.insert(text) } else { passed.remove(text) }
                            }
                            .padding(.init(top: text == first ? SectionBar.top : 20, leading: 20, bottom: 6, trailing: 20))
                    case .project(let name):
                        Text(name).type(14, .medium).foregroundStyle(Color.text3)
                            .accessibilityAddTraits(.isHeader)
                            .padding(.init(top: 10, leading: 22, bottom: 0, trailing: 22))
                    case .fold(let hidden):
                        Button(hidden > 0 ? "Show \(hidden) more" : "Show fewer") {
                            withAnimation(.glide) { allQuiet.toggle() }
                        }
                        .buttonStyle(QuietButton())
                    case .waiting(let message):
                        WaitingEntry(message: message)
                            .transition(.scale(scale: 0.9).combined(with: .opacity))
                    case .session(let session):
                        SessionEntry(session: session)
                            .transition(.scale(scale: 0.9).combined(with: .opacity))
                    }
                }
            }
            .padding(.bottom, 40)
        }
        .coordinateSpace(.named("list"))
        .scrollIndicators(.hidden)
    }

    private var header: some View {
        HStack(spacing: 10) {
            Logo().fill(.white).frame(width: 28, height: 28)
            Text("Feresa").type(24, .semibold).tracking(-0.5)
            Spacer()
            Button("Files", systemImage: "folder") { model.path.append(.files) }
                .labelStyle(.iconOnly)
                .buttonStyle(RoundButton())
                .overlay(alignment: .topTrailing) {
                    if model.files.hasNews {
                        Circle().fill(.white).frame(width: 9, height: 9).padding(3).background(Color.page, in: .circle)
                            .allowsHitTesting(false)
                            .transition(.scale)
                    }
                }
                .animation(.pop, value: model.files.hasNews)
                .accessibilityValue(model.files.hasNews ? "New" : "")
            Button("New session", systemImage: "plus") { model.path.append(.newSession) }
                .labelStyle(.iconOnly)
                .buttonStyle(RoundButton())
            Button("Settings", systemImage: "slider.horizontal.3") { model.path.append(.settings) }
                .labelStyle(.iconOnly)
                .buttonStyle(RoundButton())
        }
        .padding(.init(top: 10, leading: 20, bottom: 14, trailing: 20))
    }

    private var nothing: some View {
        VStack(spacing: 14) {
            StatusMark(kind: .finished, size: 56).accessibilityHidden(true)
            Text(model.home.seenMs == nil && !model.away ? "Connecting to your PC…" : "Nothing here yet")
                .type(20, .semibold)
            if model.home.seenMs != nil {
                Text("Start a session with the plus above, or on your PC.").foregroundStyle(Color.text2)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.init(top: 150, leading: 40, bottom: 0, trailing: 40))
    }
}

/// The section being read, over the list. Its word rolls into the next one's as that section comes up.
private struct SectionBar: View {
    static let top: CGFloat = 8
    let titles: [String]
    let current: String
    let count: Int

    var body: some View {
        HStack(spacing: 9) {
            RollingWord(words: titles.map { $0.uppercased() }, word: current.uppercased())
                .type(13, .semibold)
            if count > 1 { CountPill(count: count).transition(.scale(scale: 0.6).combined(with: .opacity)) }
        }
        .foregroundStyle(Color.text2)
        .animation(.glide, value: current)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(current)
        .accessibilityIdentifier("section")
        .accessibilityAddTraits(.isHeader)
        .allowsHitTesting(false)
    }
}

/// Each letter is a wheel with that letter of every word on it, so a later word comes from below and an earlier
/// one from above. The wheels turn one after the other.
private struct RollingWord: View {
    let words: [String]
    let word: String
    @ScaledMetric(relativeTo: .footnote) private var line: CGFloat = 20
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        let at = words.firstIndex(of: word) ?? 0
        let step = min(0.03, 0.24 / Double(max(1, words.map(\.count).max() ?? 1)))
        Text(word)
            .hidden()
            .frame(height: line)
            .overlay(alignment: .leading) {
                ZStack(alignment: .leading) {
                    ForEach(Array(words.enumerated()), id: \.element) { i, each in
                        HStack(spacing: 0) {
                            ForEach(Array(each.enumerated()), id: \.offset) { place, letter in
                                Text(String(letter))
                                    .offset(y: CGFloat(i - at) * line)
                                    .animation(still ? nil : .glide.delay(Double(place) * step), value: word)
                            }
                        }
                        .fixedSize()
                    }
                }
            }
            // Open to the side, as a longer word is on its way before there is room for it.
            .mask(alignment: .leading) { Rectangle().padding(.leading, -3).padding(.trailing, -300) }
            .tracking(0.8)
    }
}

struct AwayCard: View {
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 11) {
                StatusMark(kind: .idle)
                Text(model.hasSeveral ? "Can't reach your devices" : "Can't reach your PC").type(17, .semibold)
                Spacer()
                if let seen = model.home.seenMs {
                    Text(lastSeen(seen)).type(14).foregroundStyle(Color.text3)
                }
            }
            Text(
                model.hasSeveral
                    ? "They may be asleep, off or without internet. Messages you send now go out when they are back."
                    : "It may be asleep, off or without internet. Messages you send now go out when it is back.")
                .type(15.5)
                .foregroundStyle(Color.text2)
        }
        .padding(16)
        .surface()
        .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
    }

    private func lastSeen(_ ms: Int64) -> String {
        let at = Date(timeIntervalSince1970: Double(ms) / 1000)
        return Calendar.current.isDateInToday(at)
            ? at.formatted(date: .omitted, time: .shortened) : at.formatted(.dateTime.day().month())
    }
}

/// A message that is not with the PC yet.
private struct WaitingEntry: View {
    let message: WaitingMessage
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { model.path.append(.chat(thread: message.threadId)) } label: {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .firstTextBaseline, spacing: 11) {
                        Text(message.title.isEmpty ? "Chat" : message.title).type(17, .semibold).lineLimit(1)
                        Spacer(minLength: 0)
                        Text(model.place(message.project, of: message.threadId)).type(14).foregroundStyle(Color.text3).lineLimit(1)
                    }
                    if !message.text.isEmpty {
                        Text(message.text).type(15.5).foregroundStyle(Color.text2).lineLimit(3)
                            .multilineTextAlignment(.leading)
                    }
                    if message.pictures > 0 {
                        Label(message.pictures == 1 ? "1 picture" : "\(message.pictures) pictures", systemImage: "photo")
                            .type(14).foregroundStyle(Color.text3)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(SurfaceButton())
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                WaitingWords(message: message).type(14).foregroundStyle(Color.text3)
                Spacer(minLength: 0)
                if message.canChange { WaitingButtons(message: message) }
            }
            .padding(.top, 8)
            .padding(.bottom, message.canChange ? -6 : 0)
        }
        .padding(16)
        .surface()
        .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
    }
}

private struct SessionEntry: View {
    let session: HomeSession
    @Environment(Model.self) private var model

    var body: some View {
        switch session.group {
        case .needsYou:
            VStack(alignment: .leading, spacing: 0) {
                Button(action: openChat) { VStack(alignment: .leading, spacing: 4) {
                        head
                        PlaceLine(session: session)
                    }
                }
                .buttonStyle(SurfaceButton())
                ForEach(session.asks.filter { $0.state == .pending || model.answering[$0.itemId] != nil }, id: \.itemId) {
                    HomeAsk(ask: $0)
                }
            }
            .padding(16)
            .surface()
            .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
        case .working:
            Button(action: openChat) {
                VStack(alignment: .leading, spacing: 6) {
                    head
                    if let line = session.line {
                        Text(line).type(14.5).foregroundStyle(Color.text3).lineLimit(1)
                    }
                    PlaceLine(session: session)
                }
                .padding(16)
                .surface()
            }
            .buttonStyle(SurfaceButton())
            .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
        case .unread, .quiet:
            Button(action: openChat) {
                HStack(spacing: 13) {
                    mark
                    VStack(alignment: .leading, spacing: 1) {
                        TitleLine(session: session, weight: .medium)
                        // Quiet ones stand under their project's name.
                        PlaceLine(session: session, withProject: session.group == .unread)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Ago(ms: session.atMs)
                        .type(14)
                        .foregroundStyle(Color.text3)
                        .frame(maxHeight: .infinity, alignment: .top)
                        .padding(.top, 2)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 11)
                .frame(minHeight: 62)
            }
            .buttonStyle(SurfaceButton())
            .padding(.horizontal, 10)
        }
    }

    private var head: some View {
        HStack(spacing: 11) {
            mark
            TitleLine(session: session, weight: .semibold)
            Spacer(minLength: 0)
            Ago(ms: session.atMs).type(14).foregroundStyle(Color.text3)
        }
    }

    @ViewBuilder private var mark: some View {
        if session.movedTo != nil {
            Image(systemName: "laptopcomputer").type(14).foregroundStyle(Color.text3).frame(width: 20, height: 20)
                .accessibilityHidden(true)
        } else {
            StatusMark(kind: session.mark.kind)
        }
    }

    private func openChat() { model.path.append(.chat(thread: session.threadId)) }
}

/// A session's title and the issues it was started from.
private struct TitleLine: View {
    let session: HomeSession
    let weight: Font.Weight

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            Text(session.title).type(17, weight)
            if let first = session.issues.first {
                Text(session.issues.count > 1 ? "#\(first) +\(session.issues.count - 1)" : "#\(first)")
                    .type(14.5)
                    .foregroundStyle(Color.text3)
                    .fixedSize()
                    .accessibilityLabel(session.issues.map { "issue \($0)" }.joined(separator: ", "))
            }
        }
        .lineLimit(1)
    }
}

/// Where a session works, and how its pull request goes.
private struct PlaceLine: View {
    let session: HomeSession
    var withProject = true
    @Environment(Model.self) private var model

    var body: some View {
        // Nil while there is only one.
        let device = model.device(model.home.on[session.sessionId])
        if device != nil || !place.isEmpty || session.pull != nil {
            HStack(spacing: 8) {
                if let device { DeviceLabel(device: device).layoutPriority(1) }
                if !place.isEmpty { Text(place).lineLimit(1).truncationMode(.middle) }
                if let pull = session.pull { PullBadge(pull: pull) }
            }
            .type(14)
            .foregroundStyle(Color.text3)
        }
    }

    private var place: String {
        let at = session.movedTo.map { "Moved to \($0)" } ?? session.branch
        return [withProject ? session.project : nil, at].compactMap(\.self).joined(separator: ", ")
    }
}

private struct PullBadge: View {
    let pull: PullMark
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        HStack(spacing: 3) {
            PullShape().stroke(style: StrokeStyle(lineWidth: 1.3, lineCap: .round, lineJoin: .round))
                .frame(width: 14, height: 14)
                .phaseAnimator(pull.state == .checking && !still ? [1, 0.4] : [1]) { mark, light in
                    mark.opacity(light)
                } animation: { _ in .easeInOut(duration: 0.9) }
            Text("#\(pull.number)").monospacedDigit()
        }
        .type(13.5)
        .foregroundStyle(color)
        .fixedSize()
        .accessibilityElement()
        .accessibilityLabel("Pull request \(pull.number), \(words)")
    }

    private var color: Color {
        switch pull.state {
        case .checking: .frost
        case .passed: .text1
        case .failed: .failed
        case .merged: .merged
        case .open, .closed: .text3
        }
    }

    private var words: String {
        switch pull.state {
        case .checking: "checks running"
        case .passed: "checks passed"
        case .failed: "checks failed"
        case .merged: "merged"
        case .closed: "closed"
        case .open: "open"
        }
    }
}

/// The PC's pull request mark, on its 16 point grid.
private nonisolated struct PullShape: Shape {
    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 16
        func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x * unit, y: y * unit) }
        var path = Path()
        for centre in [at(4, 3.5), at(4, 12.5), at(12, 12.5)] {
            let reach = 1.7 * unit
            path.addEllipse(in: CGRect(x: centre.x - reach, y: centre.y - reach, width: 2 * reach, height: 2 * reach))
        }
        path.move(to: at(4, 5.2))
        path.addLine(to: at(4, 10.8))
        path.move(to: at(12, 10.8))
        path.addLine(to: at(12, 6.5))
        path.addQuadCurve(to: at(10, 4.5), control: at(12, 4.5))
        path.addLine(to: at(7.5, 4.5))
        path.move(to: at(9.3, 2.5))
        path.addLine(to: at(7.3, 4.5))
        path.addLine(to: at(9.3, 6.5))
        return path
    }
}

/// What waits, on Home: a permission is answered here, a question or a plan on its own page.
private struct HomeAsk: View {
    let ask: Ask
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(words)
                .type(15.5)
                .foregroundStyle(Color.text2)
                // What is allowed here is never cut.
                .lineLimit(ask.hasOwnPage ? 4 : nil)
                .padding(.top, 8)
            switch ask.kind {
            case .permission(_, let detail, _, _):
                if let detail { CommandText(text: detail).padding(.top, 12) }
                PermissionButtons(ask: ask, withSession: false).padding(.top, 14)
            case .question, .plan:
                Button(ask.isPlan ? "Read the plan" : "Answer") {
                    model.path.append(.ask(thread: ask.threadId, item: ask.itemId))
                }
                .buttonStyle(PillButton(main: true))
                .padding(.top, 14)
            case .unknown:
                EmptyView()
            }
        }
    }

    private var words: String {
        switch ask.kind {
        case .permission(let title, _, _, _): title
        case .question(let prompts, _): prompts.first?.question ?? "Has a question"
        case .plan: "Has a plan for you to review"
        case .unknown: "Needs an answer on \(model.pc(of: ask.threadId))"
        }
    }
}

extension Ask {
    var isPlan: Bool { if case .plan = kind { true } else { false } }
}

extension Mark {
    var kind: StatusMark.Kind {
        switch self {
        case .needsYou: .needsYou
        case .running: .running
        case .finished: .finished
        case .failed: .failed
        case .idle: .idle
        }
    }
}
