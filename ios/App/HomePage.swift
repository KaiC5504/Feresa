import FeresaLink
import SwiftUI

/// What waits for the owner, then the sessions of each project, then those of devices that are off.
struct HomePage: View {
    @Environment(Model.self) private var model
    /// The projects whose older sessions show.
    @State private var opened: Set<String> = []
    /// The devices that are off whose sessions the owner opened or closed.
    @State private var unfolded: [String: Bool] = [:]

    var body: some View {
        let waits = model.waits
        let groups = model.projects(without: waits)
        let off = model.offGroups
        VStack(spacing: 0) {
            PlaceTitle(text: "Feresa")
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
                    ForEach(groups) { group in
                        section(group).transition(.scale(scale: 0.96).combined(with: .opacity))
                    }
                    ForEach(off) { group in
                        fold(group).transition(.scale(scale: 0.96).combined(with: .opacity))
                    }
                    if waits.isEmpty, groups.isEmpty, off.isEmpty, model.home.waiting.isEmpty { nothing }
                }
            }
            .placeList(.home)
            .refreshable { await model.refresh() }
        }
    }

    private func section(_ group: ProjectGroup) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            GroupTitle(name: group.name, device: group.device, working: group.sessions.count { $0.mark == .running })
            SessionList(sessions: group.sessions, of: group.name, isOpen: isOpen(group.id)) { session, isFirst in
                SessionRow(
                    session: session, device: group.device == nil ? model.unusualDevice(of: session) : nil, isFirst: isFirst)
            }
            .background(Color.sheet, in: .rect(cornerRadius: 24, style: .continuous))
            .clipShape(.rect(cornerRadius: 24, style: .continuous))
            .padding(.horizontal, 16)
        }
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
            Text(model.home.seenMs == nil && !model.away ? "Connecting to your PC…" : "Nothing here yet")
                .type(20, .semibold)
            if model.home.seenMs != nil {
                Text("Start a session with the plus below, or on your PC.").foregroundStyle(Color.text2)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.init(top: 150, leading: 40, bottom: 0, trailing: 40))
    }
}

/// Rows of sessions, with the older ones behind a button.
private struct SessionList<Row: View>: View {
    let sessions: [HomeSession]
    let name: String
    @Binding var isOpen: Bool
    let row: (HomeSession, _ isFirst: Bool) -> Row
    private let quietShown = 2

    init(
        sessions: [HomeSession], of name: String, isOpen: Binding<Bool>,
        @ViewBuilder row: @escaping (HomeSession, _ isFirst: Bool) -> Row
    ) {
        (self.sessions, self.name, _isOpen, self.row) = (sessions, name, isOpen, row)
    }

    var body: some View {
        let quiet = sessions.count { $0.group == .quiet }
        let left = isOpen ? 0 : max(0, quiet - quietShown)
        let shown = sessions.dropLast(left)
        VStack(spacing: 0) {
            ForEach(shown, id: \.sessionId) { row($0, $0.sessionId == shown.first?.sessionId) }
            if quiet > quietShown {
                Button(isOpen ? "Show fewer" : "Show \(left) more") { withAnimation(.glide) { isOpen.toggle() } }
                    .buttonStyle(QuietButton())
                    .overlay(alignment: .top) { Rectangle().fill(Color.hair).frame(height: 1).padding(.leading, SessionRow.text) }
                    .accessibilityHint("Older sessions of \(name)")
            }
        }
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

/// The sessions of one project, those at work first.
struct ProjectGroup: Identifiable {
    let id: String
    let name: String
    let sessions: [HomeSession]
    /// Where all of them are, when that is not where most sessions are.
    let device: PairedDevice?
}

extension Model {
    /// Everything that waits for the owner, the one that has waited longest first. What a device that is off asks can't be
    /// answered, and is with its sessions below.
    var waits: [Ask] {
        home.sessions.filter { !isOff($0) }.flatMap(\.asks).filter { $0.state == .pending || answering[$0.itemId] != nil }
    }

    /// The projects by what goes on in them. A session that waits is on the card above and not here as well.
    func projects(without waits: [Ask]) -> [ProjectGroup] {
        let above = Set(waits.map(\.sessionId))
        var names: [String] = []
        var sessions: [String: [HomeSession]] = [:]
        for session in home.sessions where !above.contains(session.sessionId) && !isOff(session) {
            if sessions[session.project] == nil { names.append(session.project) }
            sessions[session.project, default: []].append(session)
        }
        return names.map { name in
            let own = sessions[name] ?? []
            let places = Set(own.map { unusualDevice(of: $0)?.id })
            return ProjectGroup(
                id: name, name: name.isEmpty ? "No project" : name, sessions: own,
                device: places.count == 1 ? device(places.first ?? nil) : nil)
        }
    }

    var offGroups: [OffGroup] {
        home.devices.filter { off.contains($0.id) }.compactMap { device in
            let own = home.sessions.filter { !hasSeveral || home.on[$0.sessionId] == device.id }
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

private struct GroupTitle: View {
    let name: String
    var device: PairedDevice?
    var working = 0

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(name).lineLimit(1).accessibilityAddTraits(.isHeader)
            if let device { DeviceLabel(device: device).type(14).lineLimit(1) }
            Spacer(minLength: 0)
            if working > 0 { Text("\(working) working").contentTransition(.numericText()).fixedSize() }
        }
        .type(14, .semibold)
        .foregroundStyle(Color(hex: 0x9a9a9a))
        .padding(.init(top: 24, leading: 24, bottom: 8, trailing: 24))
    }
}
