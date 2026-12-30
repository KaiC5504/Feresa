import FeresaLink
import SwiftUI

/// What waits for the owner, then the sessions of each project.
struct HomePage: View {
    @Environment(Model.self) private var model
    /// The projects whose older sessions show.
    @State private var opened: Set<String> = []
    private static let quietShown = 2

    var body: some View {
        let waits = model.waits
        let groups = model.projects(without: waits)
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
                    if waits.isEmpty, groups.isEmpty, model.home.waiting.isEmpty { nothing }
                }
            }
            .placeList(.home)
            .refreshable { await model.refresh() }
        }
    }

    private func section(_ group: ProjectGroup) -> some View {
        let quiet = group.sessions.filter { $0.group == .quiet }
        let isOpen = opened.contains(group.id)
        let left = isOpen ? 0 : max(0, quiet.count - Self.quietShown)
        let shown = left > 0 ? Array(group.sessions.dropLast(left)) : group.sessions
        return VStack(alignment: .leading, spacing: 0) {
            GroupTitle(name: group.name, device: group.device, working: group.sessions.count { $0.mark == .running })
            VStack(spacing: 0) {
                ForEach(shown, id: \.sessionId) { session in
                    SessionRow(
                        session: session, device: group.device == nil ? model.unusualDevice(of: session) : nil,
                        isFirst: session.sessionId == shown.first?.sessionId)
                }
                if quiet.count > Self.quietShown {
                    Button(isOpen ? "Show fewer" : "Show \(left) more") {
                        withAnimation(.glide) { opened.formSymmetricDifference([group.id]) }
                    }
                    .buttonStyle(QuietButton())
                    .overlay(alignment: .top) { Rectangle().fill(Color.hair).frame(height: 1).padding(.leading, SessionRow.text) }
                    .accessibilityHint("Older sessions of \(group.name)")
                }
            }
            .background(Color.sheet, in: .rect(cornerRadius: 24, style: .continuous))
            .clipShape(.rect(cornerRadius: 24, style: .continuous))
            .padding(.horizontal, 16)
        }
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

/// The sessions of one project, those at work first.
struct ProjectGroup: Identifiable {
    let id: String
    let name: String
    let sessions: [HomeSession]
    /// Where all of them are, when that is not where most sessions are.
    let device: PairedDevice?
}

extension Model {
    /// Everything that waits for the owner, the one that has waited longest first.
    var waits: [Ask] {
        home.sessions.flatMap(\.asks).filter { $0.state == .pending || answering[$0.itemId] != nil }
    }

    /// The projects by what goes on in them. A session that waits is on the card above and not here as well.
    func projects(without waits: [Ask]) -> [ProjectGroup] {
        let above = Set(waits.map(\.sessionId))
        var names: [String] = []
        var sessions: [String: [HomeSession]] = [:]
        for session in home.sessions where !above.contains(session.sessionId) {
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

    /// The device of a session that is not on the one most of them are on.
    func unusualDevice(of session: HomeSession) -> PairedDevice? {
        guard hasSeveral, let own = home.on[session.sessionId] else { return nil }
        let counts = Dictionary(home.on.values.map { ($0, 1) }, uniquingKeysWith: +)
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
