import FeresaLink
import SwiftUI

/// Whether anything waits for the owner, then what goes on, then what waits for something else, then the quiet sessions
/// folded by project, then those of devices that are off.
struct HomePage: View {
    @Environment(Model.self) private var model
    /// The projects whose quiet sessions show.
    @State private var open: Set<String> = []
    /// The projects and devices of which all sessions show.
    @State private var opened: Set<String> = []
    /// The devices that are off whose sessions the owner opened or closed.
    @State private var unfolded: [String: Bool] = [:]

    var body: some View {
        let waits = model.waits
        let live = model.live(without: waits)
        let working = live.filter { !$0.isWaiting }, waiting = live.filter(\.isWaiting)
        let quiet = model.quiet(without: waits)
        let off = model.offGroups
        VStack(spacing: 0) {
            let words = model.headline(waits: waits, live: live)
            PlaceTitle(text: words.title ?? "Feresa", below: words.below, hasLogo: words.title == nil).animation(.glide, value: words.title)
            NotifyLine()
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if model.away { AwayCard().transition(.scale(scale: 0.86).combined(with: .opacity)) }
                    if !waits.isEmpty { WaitDeck(asks: waits).padding(.top, 8).transition(.scale(scale: 0.9).combined(with: .opacity)) }
                    if !model.home.waiting.isEmpty {
                        GroupTitle(name: "Waiting to send")
                        ForEach(model.home.waiting, id: \.sendId) {
                            WaitingEntry(message: $0).transition(.scale(scale: 0.9).combined(with: .opacity))
                        }
                    }
                    if !working.isEmpty { card(working).padding(.top, 16).transition(.scale(scale: 0.96).combined(with: .opacity)) }
                    if !waiting.isEmpty {
                        VStack(alignment: .leading, spacing: 0) {
                            GroupTitle(name: "Waiting")
                            card(waiting)
                        }
                        .transition(.scale(scale: 0.96).combined(with: .opacity))
                    }
                    if !quiet.isEmpty { QuietCard(groups: quiet, open: $open, opened: $opened).transition(.scale(scale: 0.96).combined(with: .opacity)) }
                    ForEach(off) { group in
                        fold(group).transition(.scale(scale: 0.96).combined(with: .opacity))
                    }
                    if waits.isEmpty, live.isEmpty, quiet.isEmpty, off.isEmpty, model.home.waiting.isEmpty { nothing }
                }
            }
            .placeList(.home)
            .refreshable { await model.refresh() }
        }
        .sheet(item: Binding { canAsk ? model.removal : nil } set: { if $0 == nil, canAsk { model.removal = nil } }) {
            DeleteSheet(removal: $0)
        }
        .onChange(of: canAsk) {
            // By the time Home is back the question may not be true any more; an answer still is.
            if !canAsk, case .ask = model.removal?.step { model.removal = nil }
        }
        #if DEBUG
        .onAppear { if DemoScreen.asked == .bins { open = Set(quiet.map(\.id)) } }
        #endif
    }

    /// It would stand over the cover, over what waits and over another page.
    private var canAsk: Bool { model.isAt(.home) && !model.lock.covers && model.asking == nil }

    private func card(_ sessions: [HomeSession]) -> some View {
        VStack(spacing: 0) {
            ForEach(sessions, id: \.sessionId) { session in
                SessionRow(session: session, device: nil, isFirst: session.sessionId == sessions.first?.sessionId)
            }
        }
        .listCard()
    }

    private func fold(_ group: OffGroup) -> some View {
        let isUnfolded = unfolded[group.id] ?? model.allOff
        return VStack(spacing: 0) {
            Button { withAnimation(.glide) { unfolded[group.id] = !isUnfolded } } label: {
                OffLine(group: group, isUnfolded: isUnfolded)
            }
            .buttonStyle(SurfaceButton())
            .accessibilityValue(isUnfolded ? "Open" : "Closed")
            if isUnfolded {
                SessionList(sessions: group.sessions, of: group.device.name, isOpen: isOpen(group.id)) { session, _ in
                    SessionRow(session: session, device: nil, isFirst: false, isOff: true)
                }
                .transition(.opacity)
            }
        }
        .background(Color(hex: 0x1c1c1c), in: .rect(cornerRadius: 24, style: .continuous))
        .clipShape(.rect(cornerRadius: 24, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 24, style: .continuous).strokeBorder(Color.hair) }
        .padding(.horizontal, 16)
        .padding(.top, 24)
    }

    private func isOpen(_ id: String) -> Binding<Bool> {
        Binding { opened.contains(id) } set: { if $0 { opened.insert(id) } else { opened.remove(id) } }
    }

    private var nothing: some View {
        VStack(spacing: 14) {
            StatusMark(kind: .finished, size: 56).accessibilityHidden(true)
            Text(model.home.seenMs == nil && !model.away ? "Connecting to your \(model.hasSeveral ? "devices" : "PC")…" : "Nothing here yet")
                .type(20, .semibold)
            if model.home.seenMs != nil {
                Text("Start a session with the plus below, or on \(model.hasSeveral ? "one of your devices" : "your PC").")
                    .foregroundStyle(Color.text2)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.init(top: 150, leading: 40, bottom: 0, trailing: 40))
    }
}

/// Rows of sessions, with the last ones behind a button.
struct SessionList<Row: View>: View {
    let sessions: [HomeSession]
    let name: String
    /// Where the line above its button begins.
    let inset: CGFloat
    @Binding var isOpen: Bool
    /// Also told whether it is the first.
    let row: (HomeSession, Bool) -> Row
    private let quietShown = 8

    init(
        sessions: [HomeSession], of name: String, inset: CGFloat = SessionRow.text, isOpen: Binding<Bool>,
        @ViewBuilder row: @escaping (HomeSession, Bool) -> Row
    ) {
        (self.sessions, self.name, self.inset, _isOpen, self.row) = (sessions, name, inset, isOpen, row)
    }

    var body: some View {
        let quiet = sessions.count { $0.group == .quiet }
        let left = isOpen ? 0 : max(0, quiet - quietShown)
        let shown = sessions.dropLast(left)
        VStack(spacing: 0) {
            ForEach(shown, id: \.sessionId) { session in
                row(session, session.sessionId == shown.first?.sessionId)
                    .transition(.asymmetric(insertion: .opacity, removal: .opacity.animation(.easeOut(duration: 0.15))))
            }
            if quiet > quietShown {
                Button(isOpen ? "Show fewer" : "Show \(left) more") { withAnimation(.glide) { isOpen.toggle() } }
                    .buttonStyle(QuietButton())
                    .overlay(alignment: .top) { Rectangle().fill(Color.hair).frame(height: 1).padding(.leading, inset) }
                    .accessibilityHint("The other sessions of \(name)")
            }
        }
    }
}

extension View {
    func listCard() -> some View {
        background(Color.sheet, in: .rect(cornerRadius: 24, style: .continuous))
            .clipShape(.rect(cornerRadius: 24, style: .continuous))
            .padding(.horizontal, 16)
    }
}

/// The one line that the sessions of a device that is off fold into.
private struct OffLine: View {
    let group: OffGroup
    let isUnfolded: Bool
    @Environment(Model.self) private var model

    var body: some View {
        let count = "\(group.sessions.count) session\(group.sessions.count == 1 ? "" : "s")"
        // The card above says it of an only device, but not while the app tries to reach it.
        let isSaid = model.away && !model.hasSeveral
        HStack(spacing: 14) {
            Icon(group.device.icon, size: 20).frame(width: 34)
            VStack(alignment: .leading, spacing: 2) {
                Text(isSaid ? count : "\(model.name(group.device).leading) is off").type(17, .medium).lineLimit(1)
                Text(isSaid ? "As last seen" : group.device.seenMs.map { "\(count), last seen \(lastSeen($0))" } ?? count)
                    .type(15).lineLimit(1)
            }
            Spacer(minLength: 0)
            Icon(.chevron, size: 18).rotationEffect(.degrees(isUnfolded ? 90 : 0))
        }
        .foregroundStyle(Color.text3)
        .padding(.vertical, 11)
        .padding(.horizontal, 16)
        .frame(minHeight: 66)
    }
}

/// What a device that is off had when it was last seen.
struct OffGroup: Identifiable {
    let device: PairedDevice
    let sessions: [HomeSession]
    var id: String { device.id }
}

/// The quiet sessions of one project, in the owner's order.
struct ProjectGroup: Identifiable {
    let id: String
    let name: String
    let sessions: [HomeSession]
}

extension HomeSession {
    /// Nobody has to do anything: it goes on by itself once what it waits for is there.
    var isWaiting: Bool { waits != nil && group == .working }
}

extension Model {
    /// The mark of a chat, which does not work while its session waits.
    func kind(_ mark: Mark, of thread: String) -> StatusMark.Kind {
        guard mark != .needsYou, mark != .failed,
              home.sessions.contains(where: { $0.threadId == thread && $0.isWaiting && !isOff($0) }) else { return mark.kind }
        return .waiting
    }

    /// Everything that waits for the owner, the one that has waited longest first. What a device that is off asks can't be
    /// answered, and is with its sessions below.
    var waits: [Ask] {
        home.sessions.filter { !isOff($0) }.flatMap(\.asks).filter { $0.state == .pending || answering[$0.itemId] != nil }
    }

    /// Everything it asks has an answer that has yet to reach its device.
    func isAnswered(_ session: HomeSession) -> Bool {
        let open = session.asks.filter { $0.state == .pending }
        return !open.isEmpty && open.allSatisfy { unsent.contains($0.itemId) || answering[$0.itemId] != nil }
    }

    /// What has ended since the owner last looked, then what works or waits. A session that asks is on the card above and not here as well.
    func live(without waits: [Ask]) -> [HomeSession] {
        let rest = below(waits).filter { $0.group != .quiet }
        return rest.filter { $0.group == .unread } + rest.filter { $0.group != .unread }
    }

    func quiet(without waits: [Ask]) -> [ProjectGroup] {
        let quiet = below(waits).filter { $0.group == .quiet }
        var names: [String] = []
        for session in quiet where !names.contains(session.project) { names.append(session.project) }
        return QuietOrder.arranged(names, by: quietOrder.projects).map { name in
            let own = Dictionary(quiet.filter { $0.project == name }.map { ($0.sessionId, $0) }) { first, _ in first }
            let newest = quiet.filter { $0.project == name }.map(\.sessionId)
            let order = QuietOrder.arranged(newest, by: quietOrder.sessions[name] ?? [])
            return ProjectGroup(id: name, name: name.isEmpty ? "No project" : name, sessions: order.compactMap { own[$0] })
        }
    }

    private func below(_ waits: [Ask]) -> [HomeSession] {
        let above = Set(waits.map(\.sessionId))
        return home.sessions.filter { !above.contains($0.sessionId) && !isOff($0) && !deleting.contains($0.sessionId) }
    }

    /// What needs the owner or has ended, in the title's words, and the rest of what goes on.
    func headline(waits: [Ask], live: [HomeSession]) -> (title: String?, below: String?) {
        let failed = live.count { $0.mark == .failed }, finished = live.count { $0.group == .unread } - failed
        let waiting = live.count(where: \.isWaiting), working = live.count { $0.group == .working } - waiting
        var parts: [String] = []
        if !waits.isEmpty { parts.append(waits.count == 1 ? "1 needs you" : "\(waits.count) need you") }
        let refused = home.waiting.count { $0.refused != nil }
        if refused > 0 { parts.append("\(refused) not sent") }
        if failed > 0 { parts.append("\(failed) failed") }
        if finished > 0 { parts.append("\(finished) finished") }
        let title = parts.first
        if working > 0 { parts.append("\(working) working") }
        if waiting > 0 { parts.append("\(waiting) waiting") }
        let rest = parts.dropFirst(title == nil ? 0 : 1).joined(separator: ", ")
        return (title, rest.isEmpty ? nil : rest)
    }

    var offGroups: [OffGroup] {
        home.devices.filter { off.contains($0.id) }.compactMap { device in
            let own = home.sessions.filter { (!hasSeveral || home.on[$0.sessionId] == device.id) && !deleting.contains($0.sessionId) }
            return own.isEmpty ? nil : OffGroup(device: device, sessions: own)
        }
    }

    var allOff: Bool { home.devices.allSatisfy { off.contains($0.id) } }

    /// The device of a session that is not on the one most of them are on, of the devices that are not off.
    func unusualDevice(of session: HomeSession) -> PairedDevice? {
        guard hasSeveral, let own = home.on[session.sessionId] else { return nil }
        let counts = Dictionary(home.on.values.filter { !off.contains($0) }.map { ($0, 1) }, uniquingKeysWith: +)
        let most = home.devices.max { (counts[$0.id] ?? 0) < (counts[$1.id] ?? 0) }
        return own == most?.id ? nil : device(own)
    }

    func refresh() async { await phone?.connect() }
}

struct GroupTitle: View {
    let name: String

    var body: some View {
        Text(name)
            .accessibilityAddTraits(.isHeader)
            .type(14, .semibold)
            .foregroundStyle(Color(hex: 0x9a9a9a))
            .padding(.init(top: 24, leading: 24, bottom: 8, trailing: 24))
    }
}
