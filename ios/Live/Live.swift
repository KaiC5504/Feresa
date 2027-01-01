import ActivityKit
import SwiftUI
import WidgetKit

@main
struct FeresaLiveBundle: WidgetBundle {
    var body: some Widget { LiveCard() }
}

struct LiveCard: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: FeresaCard.self) { context in
            LockCard(shown: drawn(context))
                .activityBackgroundTint(Color(hex: 0x101011).opacity(0.92))
                .activitySystemActionForegroundColor(.white)
        } dynamicIsland: { context in
            let shown = Shown(context)
            return DynamicIsland {
                // iOS cuts anything past 160 points, camera included, so the title sits beside the camera's row.
                DynamicIslandExpandedRegion(.leading, priority: 1) {
                    if shown.waits || shown.rings.isEmpty {
                        CardTitle(shown: shown).dynamicIsland(verticalPlacement: .belowIfTooWide)
                    }
                }
                DynamicIslandExpandedRegion(.bottom) { IslandBody(shown: shown) }
            } compactLeading: {
                if let asks = shown.asks, let project = asks.project {
                    ProjectFace(project: project, icon: asks.icon, size: 23, isRound: true)
                        .accessibilityElement()
                        .accessibilityLabel(shown.spoken)
                } else {
                    IslandSide(ring: shown.rings.first, mark: shown.mark)
                }
            } compactTrailing: {
                IslandSide(ring: shown.rings.dropFirst().first, mark: shown.mark)
            } minimal: {
                IslandSide(ring: shown.rings.first, mark: shown.mark)
            }
            .widgetURL(shown.link)
        }
    }
}

private func drawn(_ context: ActivityViewContext<FeresaCard>) -> Shown {
    let shown = Shown(context)
    let state = shown.state
    let counts = "\(state.kind.rawValue), waiting: \(state.waiting), working: \(state.working)"
    let text = shown.words == nil ? "drawn without its text" : "drawn"
    Common.note(.card, "\(text): \(counts)", bad: shown.words == nil)
    return shown
}

/// The card's state with its text put back.
struct Shown {
    let state: FeresaCard.ContentState
    let device: String?
    let words: CardWords?

    init(_ context: ActivityViewContext<FeresaCard>) {
        state = context.state
        device = context.attributes.device
        words = Secrets.unseal(state.sealed, as: CardWords.self)
    }

    var waits: Bool { state.kind != .working }
    var mark: StatusMark.Kind { waits ? .needsYou : .running }
    /// What works, drawn only while nothing waits and by a device that tells the projects.
    var rings: [CardWords.Line] { waits ? [] : (words?.sessions ?? []).filter { $0.project != nil } }
    /// The session that waits.
    var asks: CardWords.Line? { waits ? words?.asks : nil }
    var link: URL? { OpenLink.to(thread: state.thread, item: state.item, device: device) }

    var title: String {
        if let words { return asks?.title ?? words.title }
        return waits ? "Feresa needs you" : "Your agents are working"
    }

    var spoken: String {
        guard let asks else { return title }
        return [asks.title, asks.project, "needs you"].compactMap(\.self).joined(separator: ", ")
    }

    /// Nothing is allowed unseen: only a permission whose whole text is on the card.
    var canAnswer: Bool { state.kind == .permission && !state.cut && words != nil }
    /// A permission comes in the lines it is drawn in, broken by `card.rs`; iOS breaks anything else.
    var fitsOneLine: Bool {
        guard let detail = words?.detail, !detail.contains("\n") else { return false }
        return state.kind == .permission || detail.utf8.count <= 38
    }
}

/// One side of the small island: a session at work in its ring, else how the agents stand.
private struct IslandSide: View {
    let ring: CardWords.Line?
    let mark: StatusMark.Kind

    var body: some View {
        if let ring, let project = ring.project {
            RingFace(project: project, icon: ring.icon, steps: ring.plan, size: 17)
                .accessibilityElement()
                .accessibilityLabel(ring.spoken)
        } else {
            StatusMark(kind: mark, twinkles: false)
        }
    }
}

private struct CardTitle: View {
    let shown: Shown

    var body: some View {
        HStack(spacing: 10) {
            if let asks = shown.asks, let project = asks.project {
                ProjectFace(project: project, icon: asks.icon, size: 24, isRound: true)
            } else {
                StatusMark(kind: shown.mark, twinkles: false)
            }
            Text(shown.title).font(.system(size: 17, weight: .semibold)).lineLimit(1)
                .accessibilityLabel(shown.spoken)
        }
        .foregroundStyle(Color.text1)
    }
}

/// Every session at work side by side, each with its project in a ring. Past four, the last place holds the icons of the rest.
private struct Rings: View {
    let sessions: [CardWords.Line]
    let size: CGFloat

    var body: some View {
        if sessions.count == 1, let only = sessions.first {
            HStack(spacing: 14) {
                ring(only)
                VStack(alignment: .leading, spacing: 2) {
                    Text(only.title).font(.system(size: 17, weight: .semibold)).foregroundStyle(Color.text1)
                    Text(only.project ?? "").font(.system(size: 15)).foregroundStyle(Color.text2)
                }
                .lineLimit(1)
                Spacer(minLength: 0)
            }
            .accessibilityElement()
            .accessibilityLabel(only.spoken)
        } else {
            HStack(alignment: .top, spacing: 8) {
                ForEach(Array(sessions.prefix(sessions.count > 4 ? 3 : 4).enumerated()), id: \.offset) { _, session in
                    column(session.title) { ring(session) }
                        .accessibilityElement()
                        .accessibilityLabel(session.spoken)
                }
                if sessions.count > 4 {
                    let others = Array(sessions.dropFirst(3))
                    column("More") { rest(Array(others.prefix(4))) }
                        .accessibilityElement()
                        .accessibilityLabel("More: " + others.map(\.title).joined(separator: ", "))
                }
            }
        }
    }

    private func ring(_ session: CardWords.Line) -> some View {
        RingFace(project: session.project ?? "", icon: session.icon, steps: session.plan, size: size, line: 3)
    }

    private func column(_ title: String, @ViewBuilder face: () -> some View) -> some View {
        VStack(spacing: 6) {
            face()
            Text(title).font(.system(size: 13, weight: .semibold)).foregroundStyle(Color.text1).lineLimit(1)
        }
        .frame(maxWidth: .infinity)
    }

    private func rest(_ sessions: [CardWords.Line]) -> some View {
        let small = size * 0.44
        return LazyVGrid(columns: [GridItem(.fixed(small), spacing: 3), GridItem(.fixed(small), spacing: 3)], spacing: 3) {
            ForEach(Array(sessions.enumerated()), id: \.offset) { _, session in
                ProjectFace(project: session.project ?? "", icon: session.icon, size: small, isRound: true)
            }
        }
        .frame(width: size + 9, height: size + 9)
    }
}

private extension CardWords.Line {
    var spoken: String { [title, project, plan?.words].compactMap(\.self).joined(separator: ", ") }
}

private struct LockCard: View {
    let shown: Shown

    var body: some View {
        VStack(alignment: .leading, spacing: shown.fitsOneLine ? 12 : 8) {
            if shown.waits {
                question
                Actions(shown: shown, answerable: shown.canAnswer)
            } else if shown.rings.isEmpty {
                CardTitle(shown: shown)
            } else {
                Rings(sessions: shown.rings, size: 42)
                if let device = shown.words?.device {
                    Text(device).font(.system(size: 12.5)).foregroundStyle(Color.text3).lineLimit(1)
                        .frame(maxWidth: .infinity)
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .widgetURL(shown.link)
    }

    /// iOS cuts a card at 160 points: only what fits one line leaves room for a large icon beside it. A command has to fit
    /// there at its full size, as Allow is shown only for one that is wholly in view.
    @ViewBuilder private var question: some View {
        let detail = shown.words?.detail ?? ""
        if shown.fitsOneLine, let asks = shown.asks, let project = asks.project {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    ProjectFace(project: project, icon: asks.icon, size: 46, isRound: true)
                    VStack(alignment: .leading, spacing: 4) {
                        title {
                            Text(shown.title).font(.system(size: 17, weight: .semibold)).foregroundStyle(Color.text1).lineLimit(1)
                                .accessibilityLabel(shown.spoken)
                        }
                        .frame(minWidth: 0, idealWidth: 0, maxWidth: .infinity)
                        Detail(text: detail, lines: 1, shown: shown)
                    }
                }
                stacked(detail)
            }
        } else {
            stacked(detail)
        }
    }

    private func stacked(_ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            title { CardTitle(shown: shown) }
            if !detail.isEmpty { Detail(text: detail, lines: 3, shown: shown) }
        }
    }

    private func title(@ViewBuilder _ text: () -> some View) -> some View {
        HStack(spacing: 10) {
            text().frame(maxWidth: .infinity, alignment: .leading)
            if let device = shown.words?.device {
                Text(device).font(.system(size: 14)).foregroundStyle(Color.text3).lineLimit(1)
                    .frame(maxWidth: 120, alignment: .trailing)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
    }
}

private struct IslandBody: View {
    let shown: Shown

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if shown.waits {
                if let detail = shown.words?.detail, !detail.isEmpty { Detail(text: detail, lines: 1, shown: shown) }
                Actions(shown: shown, answerable: shown.canAnswer && shown.fitsOneLine)
            } else if !shown.rings.isEmpty {
                Rings(sessions: shown.rings, size: 42)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct Detail: View {
    let text: String
    let lines: Int
    let shown: Shown

    var body: some View {
        Text(text)
            .font(.system(size: 13.5, design: shown.state.kind == .permission ? .monospaced : .default))
            .foregroundStyle(Color(hex: 0xdddddd))
            .lineLimit(lines)
            .minimumScaleFactor(0.85)
    }
}

private struct Actions: View {
    let shown: Shown
    let answerable: Bool

    var body: some View {
        if let answer = shown.state.answer {
            Text(answer.words(on: shown.words?.device))
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(answer == .unsent ? Color.failed : .text2)
                .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
        } else if answerable {
            HStack(spacing: 10) {
                Button(intent: DenyIntent(thread: shown.state.thread, item: shown.state.item, device: shown.device)) {
                    label("Deny", .raised)
                }
                Button(intent: AllowIntent(thread: shown.state.thread, item: shown.state.item, device: shown.device)) {
                    label("Allow once", .text1, text: Color(hex: 0x111111))
                }
            }
            .buttonStyle(.plain)
        } else if let link = shown.link {
            Link(destination: link) { label("Open", Color(hex: 0x3d3d3d)) }
        }
    }

    private func label(_ words: String, _ fill: Color, text: Color = .text1) -> some View {
        Text(words)
            .font(.system(size: 15, weight: .semibold))
            .foregroundStyle(text)
            .frame(maxWidth: .infinity, minHeight: 36)
            .background(fill, in: .capsule)
            .overlay(Capsule().strokeBorder(Color.hair2))
    }
}
