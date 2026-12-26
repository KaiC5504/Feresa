import FeresaLink
import SwiftUI

/// Under the owner's message: how long the agent has been at it, and once it is done, the fold it is behind.
struct TurnLine: View {
    let turn: Turn
    let toggle: () -> Void

    var body: some View {
        VStack(spacing: 6) {
            HStack(spacing: 12) {
                if turn.folds {
                    Button(action: toggle) {
                        HStack(spacing: 7) {
                            words
                            Image(systemName: "chevron.right").type(11, .semibold)
                                .rotationEffect(.degrees(turn.open ? 90 : 0))
                        }
                        .frame(minHeight: 32)
                        .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .accessibilityValue(turn.open ? "Open" : "Closed")
                } else {
                    words.frame(minHeight: 32)
                }
                Spacer(minLength: 0)
                if let at = turn.atMs { SaidAt(ms: at) }
            }
            if !turn.bare { Rectangle().fill(Color.hair2).frame(height: 1) }
        }
        .type(15)
        .monospacedDigit()
        .foregroundStyle(Color.text3)
    }

    @ViewBuilder private var words: some View {
        if let since = turn.sinceMs {
            Seconds(since: since) { Text("Working for \(clock(ms: $0))") }
        } else {
            switch turn.state {
            case .working: Text("Working for \(clock(ms: turn.ms))")
            case .completed: Text("Worked for \(clock(ms: turn.ms))")
            case .stopped: Text("Stopped after \(clock(ms: turn.ms))")
            case .failed: Text("Failed after \(clock(ms: turn.ms))")
            case .earlier: Text("Earlier steps")
            }
        }
    }
}

/// Counts up from `since`, a time on the PC's clock.
private struct Seconds<Words: View>: View {
    let since: Int64
    @ViewBuilder let words: (UInt64) -> Words

    var body: some View {
        let start = Date(ms: since)
        TimelineView(.periodic(from: start, by: 1)) { now in
            words(UInt64(max(0, now.date.timeIntervalSince(start)) * 1000))
        }
    }
}

private extension Date {
    init(ms: Int64) { self.init(timeIntervalSince1970: Double(ms) / 1000) }
}

/// "18:46", or "24 Dec, 18:46" on another day.
private struct SaidAt: View {
    let ms: Int64

    var body: some View {
        let date = Date(ms: ms)
        let time = date.formatted(date: .omitted, time: .shortened)
        let isToday = Calendar.current.isDateInToday(date)
        Text(isToday ? time : date.formatted(.dateTime.day().month(.abbreviated)) + ", " + time)
            .type(14)
            .monospacedDigit()
            .foregroundStyle(Color.text3)
            .fixedSize()
    }
}

/// The thin line above something the agent said, with its time, and the New pill in it.
struct AnswerLine: View {
    let id: String
    let mark: AnswerMark
    /// Stays until the pill has blown away.
    @State private var hasPill = false

    var body: some View {
        HStack(spacing: 12) {
            ZStack(alignment: .leading) {
                // It runs under the pill, so it is there as the dust comes and goes.
                Rectangle().fill(hasPill ? Color.white.opacity(0.24) : .hair2).frame(height: 1)
                if hasPill { NewPill(id: id, going: !mark.isNew) { hasPill = false } }
            }
            SaidAt(ms: mark.atMs)
        }
        .frame(minHeight: 26)
        .padding(.top, mark.first ? 0 : 10)
        .onChange(of: mark.isNew, initial: true) { if mark.isNew { hasPill = true } }
    }
}

/// Claude's star while a turn is under way and nothing of it moves on the page.
struct WaitLine: View {
    let wait: Wait
    /// Else only once it has been still for a second, so it does not flash between two steps.
    let atOnce: Bool
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var began = Date.now
    @State private var shows = false

    private static let star: [String] = {
        let half = ["·", "✢", "✳\u{fe0e}", "✶", "✻", "✽"]
        return half + half.reversed()
    }()

    var body: some View {
        HStack(spacing: 9) {
            TimelineView(.animation(minimumInterval: 0.12, paused: still)) { now in
                let at = still ? 4 : Int(now.date.timeIntervalSinceReferenceDate / 0.12) % Self.star.count
                Text(Self.star[at])
            }
            .frame(width: 16)
            .accessibilityHidden(true)
            Text("Thinking…")
            Seconds(since: wait.sentMs ?? Int64(began.timeIntervalSince1970 * 1000)) {
                Text("(\(clock(ms: $0)))").foregroundStyle(Color.text3).monospacedDigit()
            }
        }
        .type(15)
        .foregroundStyle(Color.frost)
        .opacity(shows || atOnce ? 1 : 0)
        .accessibilityElement(children: .combine)
        .task {
            try? await Task.sleep(for: .seconds(1))
            if !Task.isCancelled { shows = true }
        }
    }
}

/// A compaction under way: the count falls and the bar fills as it runs.
struct CompactingCard: View {
    let compacting: Compacting

    var body: some View {
        TimelineView(.periodic(from: .now, by: 0.25)) { now in
            let elapsed = max(0, Int64(now.date.timeIntervalSince1970 * 1000) - compacting.startedMs)
            let progress = compactProgress(compacting: compacting, elapsedMs: elapsed)
            VStack(spacing: 14) {
                HStack {
                    Text("Compacting").type(16, .semibold).foregroundStyle(Color.text1)
                    Spacer()
                    Text([progress.tokens.map { shortTokens(tokens: $0) + " tokens" }, clock(ms: UInt64(elapsed))]
                        .compactMap(\.self).joined(separator: " · "))
                        .type(14)
                        .monospacedDigit()
                        .foregroundStyle(Color.text3)
                }
                MoveBar(fraction: progress.fraction)
            }
        }
        .padding(16)
        .surface()
        .accessibilityElement()
        .accessibilityLabel("Compacting the conversation")
    }
}
