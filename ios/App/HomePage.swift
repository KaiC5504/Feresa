import FeresaLink
import SwiftUI

/// Sorted by what wants the owner. One flat list, so a session that changes group moves there.
struct HomePage: View {
    @Environment(Model.self) private var model

    private enum Entry: Identifiable {
        case title(String, count: Int)
        case session(HomeSession)

        var id: String {
            switch self {
            case .title(let text, _): "title " + text
            case .session(let session): session.sessionId
            }
        }
    }

    private var entries: [Entry] {
        let groups: [(FeresaLink.Group, String)] = [
            (.needsYou, "Needs you"), (.working, "Working"), (.unread, "Since you last looked"), (.quiet, "Quiet"),
        ]
        return groups.flatMap { group, title -> [Entry] in
            let sessions = model.home.sessions.filter { $0.group == group }
            return sessions.isEmpty ? [] : [.title(title, count: sessions.count)] + sessions.map(Entry.session)
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                header
                if model.away { AwayCard().transition(.scale(scale: 0.86).combined(with: .opacity)) }
                if entries.isEmpty { nothing }
                ForEach(entries) { entry in
                    switch entry {
                    case .title(let text, let count):
                        SectionTitle(text: text, count: text == "Working" ? count : 0)
                            .padding(.init(top: 20, leading: 20, bottom: 6, trailing: 20))
                    case .session(let session):
                        SessionEntry(session: session)
                            .transition(.scale(scale: 0.9).combined(with: .opacity))
                    }
                }
            }
            .padding(.bottom, 40)
            .background(alignment: .top) { Sky().padding(.top, -62) }
        }
        .scrollIndicators(.hidden)
        .background(Color.page)
        .toolbar(.hidden, for: .navigationBar)
    }

    private var header: some View {
        HStack(spacing: 10) {
            Fin().fill(.white).frame(width: 28, height: 28)
            Text("Feresa").font(.system(size: 24, weight: .semibold)).tracking(-0.5)
            Spacer()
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
                .font(.system(size: 20, weight: .semibold))
            if model.home.seenMs != nil {
                Text("Sessions you start on your PC show up here.").foregroundStyle(Color.text2)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.init(top: 150, leading: 40, bottom: 0, trailing: 40))
    }
}

private struct AwayCard: View {
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 11) {
                StatusMark(kind: .idle)
                Text("Can't reach your PC").font(.system(size: 17, weight: .semibold))
                Spacer()
                if let seen = model.home.seenMs {
                    Text(lastSeen(seen)).font(.system(size: 14)).foregroundStyle(Color.text3)
                }
            }
            Text("It may be asleep, off or without internet. This is how things were when it was last seen.")
                .font(.system(size: 15.5))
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

private struct SessionEntry: View {
    let session: HomeSession
    @Environment(Model.self) private var model

    var body: some View {
        switch session.group {
        case .needsYou:
            VStack(alignment: .leading, spacing: 0) {
                Button(action: openChat) { head(detail: session.project) }.buttonStyle(SurfaceButton())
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
                    head(detail: session.project)
                    if let line = session.line {
                        Text(line).font(.system(size: 14.5)).foregroundStyle(Color.text3).lineLimit(1)
                    }
                }
                .padding(16)
                .surface()
            }
            .buttonStyle(SurfaceButton())
            .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
        case .unread, .quiet:
            Button(action: openChat) {
                HStack(spacing: 13) {
                    StatusMark(kind: session.mark.kind)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(session.title).font(.system(size: 17, weight: .medium))
                        Text(session.group == .unread ? session.line ?? session.project : session.project)
                            .font(.system(size: 14))
                            .foregroundStyle(Color.text3)
                    }
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Ago(ms: session.atMs)
                        .font(.system(size: 14))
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

    private func head(detail: String) -> some View {
        HStack(spacing: 11) {
            StatusMark(kind: session.mark.kind)
            Text(session.title).font(.system(size: 17, weight: .semibold)).lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 0) {
                Text(detail).lineLimit(1)
                if session.group == .working { Text(", "); Ago(ms: session.atMs) }
            }
            .font(.system(size: 14))
            .foregroundStyle(Color.text3)
            .layoutPriority(-1)
        }
    }

    private func openChat() { model.path.append(.chat(thread: session.threadId)) }
}

/// What waits, on Home: a permission is answered here, a question or a plan on its own page.
private struct HomeAsk: View {
    let ask: Ask
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(words)
                .font(.system(size: 15.5))
                .foregroundStyle(Color.text2)
                .lineLimit(4)
                .padding(.top, 8)
            switch ask.kind {
            case .permission(_, let detail, _):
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
        case .permission(let title, _, _): title
        case .question(let prompts, _): prompts.first?.question ?? "Has a question"
        case .plan: "Has a plan for you to review"
        case .unknown: "Needs an answer on your PC"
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
