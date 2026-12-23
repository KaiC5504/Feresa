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
            LockCard(shown: drawn(context.state))
                .activityBackgroundTint(Color(hex: 0x101011).opacity(0.92))
                .activitySystemActionForegroundColor(.white)
        } dynamicIsland: { context in
            guard Common.isOn(.island) else { return .empty }
            let shown = Shown(context.state)
            return DynamicIsland {
                // iOS cuts anything past 160 points, camera included, so the title sits beside the camera's row.
                DynamicIslandExpandedRegion(.leading, priority: 1) {
                    CardTitle(shown: shown).dynamicIsland(verticalPlacement: .belowIfTooWide)
                }
                DynamicIslandExpandedRegion(.bottom) { IslandBody(shown: shown) }
            } compactLeading: {
                StatusMark(kind: shown.mark, twinkles: false)
            } compactTrailing: {
                Text(shown.count, format: .number).font(.system(size: 15, weight: .semibold)).monospacedDigit()
            } minimal: {
                StatusMark(kind: shown.mark, twinkles: false)
            }
            .widgetURL(shown.link)
        }
    }
}

private extension DynamicIsland {
    /// iOS has no card without an island, so with the switch off nothing is drawn in it.
    static var empty: DynamicIsland {
        DynamicIsland {
            DynamicIslandExpandedRegion(.center) { EmptyView() }
        } compactLeading: {
            EmptyView()
        } compactTrailing: {
            EmptyView()
        } minimal: {
            EmptyView()
        }
        .contentMargins(.all, 0, for: .expanded)
        .contentMargins(.all, 0, for: .compactLeading)
        .contentMargins(.all, 0, for: .compactTrailing)
        .contentMargins(.all, 0, for: .minimal)
        .keylineTint(.clear)
    }
}

private func drawn(_ state: FeresaCard.ContentState) -> Shown {
    let shown = Shown(state)
    let counts = "\(state.kind.rawValue), waiting: \(state.waiting), working: \(state.working)"
    let text = shown.words == nil ? "drawn without its text" : "drawn"
    Common.note(.card, "\(text): \(counts), island: \(Common.isOn(.island))", bad: shown.words == nil)
    return shown
}

/// The card's state with its text put back.
struct Shown {
    let state: FeresaCard.ContentState
    let words: CardWords?

    init(_ state: FeresaCard.ContentState) {
        self.state = state
        words = Secrets.unseal(state.sealed, as: CardWords.self)
    }

    var waits: Bool { state.kind != .working }
    var mark: StatusMark.Kind { waits ? .needsYou : .running }
    var count: Int { waits ? state.waiting : state.working }
    var link: URL? { OpenLink.to(thread: state.thread, item: state.item) }

    var title: String {
        if let words { return words.title }
        return waits ? "Feresa needs you" : "Your agents are working"
    }

    /// Nothing is allowed unseen: only a permission whose whole text is on the card.
    var canAnswer: Bool { state.kind == .permission && !state.cut && words != nil }
    /// A permission comes in the lines it is drawn in, broken by `card.rs`; iOS breaks anything else.
    var fitsOneLine: Bool {
        guard let detail = words?.detail, !detail.contains("\n") else { return false }
        return state.kind == .permission || detail.utf8.count <= 38
    }
}

private struct CardTitle: View {
    let shown: Shown

    var body: some View {
        HStack(spacing: 10) {
            StatusMark(kind: shown.mark, twinkles: false)
            Text(shown.title).font(.system(size: 17, weight: .semibold)).lineLimit(1)
        }
        .foregroundStyle(Color.text1)
    }
}

private struct LockCard: View {
    let shown: Shown

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                CardTitle(shown: shown).frame(maxWidth: .infinity, alignment: .leading)
                if shown.state.waiting > 1 {
                    Text("+\(shown.state.waiting - 1) more").font(.system(size: 15, weight: .medium))
                        .foregroundStyle(Color.text2)
                }
            }
            if shown.waits {
                if let detail = shown.words?.detail, !detail.isEmpty { Detail(text: detail, lines: 3, shown: shown) }
                Actions(shown: shown, answerable: shown.canAnswer)
            }
            if let words = shown.words {
                // iOS cuts a card at 160 points: with something waiting there is room for a session under one line only.
                ForEach(Array(words.sessions.prefix(!shown.waits ? 2 : shown.fitsOneLine ? 1 : 0).enumerated()), id: \.offset) { _, session in
                    Working(session: session)
                }
                if !shown.waits, words.more > 0 {
                    Text("+\(words.more) more").font(.system(size: 14.5)).foregroundStyle(Color.text3)
                }
            }
        }
        .padding(16)
        .widgetURL(shown.link)
    }
}

private struct IslandBody: View {
    let shown: Shown

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if shown.waits {
                if let detail = shown.words?.detail, !detail.isEmpty { Detail(text: detail, lines: 1, shown: shown) }
                Actions(shown: shown, answerable: shown.canAnswer && shown.fitsOneLine)
            } else if let words = shown.words {
                ForEach(Array(words.sessions.enumerated()), id: \.offset) { _, session in Working(session: session) }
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

private struct Working: View {
    let session: CardWords.Line

    var body: some View {
        HStack(spacing: 10) {
            StatusMark(kind: .running, size: 16, twinkles: false)
            Text(session.title).font(.system(size: 15)).foregroundStyle(Color.text1).lineLimit(1).layoutPriority(1)
            Spacer(minLength: 8)
            Text(session.line).font(.system(size: 14)).foregroundStyle(Color.text3).lineLimit(1)
        }
    }
}

private struct Actions: View {
    let shown: Shown
    let answerable: Bool

    var body: some View {
        if let answer = shown.state.answer {
            Text(answer.words)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(answer == .unsent ? Color.failed : .text2)
                .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
        } else if answerable {
            HStack(spacing: 10) {
                Button(intent: DenyIntent(thread: shown.state.thread, item: shown.state.item)) {
                    label("Deny", .raised)
                }
                Button(intent: AllowIntent(thread: shown.state.thread, item: shown.state.item)) {
                    label("Allow once", Color(hex: 0x3d3d3d))
                }
            }
            .buttonStyle(.plain)
        } else if let link = shown.link {
            Link(destination: link) { label("Open", Color(hex: 0x3d3d3d)) }
        }
    }

    private func label(_ text: String, _ fill: Color) -> some View {
        Text(text)
            .font(.system(size: 15, weight: .semibold))
            .foregroundStyle(Color.text1)
            .frame(maxWidth: .infinity, minHeight: 36)
            .background(fill, in: .capsule)
            .overlay(Capsule().strokeBorder(Color.hair2))
    }
}
