import FeresaLink
import SwiftUI

/// A session on Home: how it stands, its name, and one line of what it does or how it ended.
struct SessionRow: View {
    /// Where its words begin.
    static let text: CGFloat = 16 + 34 + 14
    let session: HomeSession
    /// Said only where it is not what the others have.
    let device: PairedDevice?
    let isFirst: Bool
    /// Its device is off, so this is how it was, and its project has no heading above.
    var isOff = false
    /// The sessions beside it are of other projects.
    var namesProject = false
    @Environment(Model.self) private var model
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let line = isOff ? session.lastWords : namesProject ? session.words(after: session.project) : session.words
        let hasLine = line != nil || device != nil
        Button { model.path.append(.chat(thread: session.threadId)) } label: {
            HStack(spacing: 14) {
                mark.frame(width: 34)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(session.title)
                            .type(17, isOff || session.group == .quiet ? .medium : .semibold)
                            .foregroundStyle(isOff ? Color.text3 : .text1)
                            .lineLimit(size.isAccessibilitySize ? 3 : 1)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        if !hasLine, let pull = session.pull { PullBadge(pull: pull, isOff: isOff) }
                        Ago(ms: session.atMs).type(14).foregroundStyle(Color.text3)
                    }
                    if hasLine {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            if let line { Text(line).lineLimit(size.isAccessibilitySize ? 2 : 1).multilineTextAlignment(.leading) }
                            if let device { DeviceLabel(device: device).fixedSize() }
                            Spacer(minLength: 0)
                            if let pull = session.pull { PullBadge(pull: pull, isOff: isOff) }
                        }
                        .type(15)
                        .foregroundStyle(isOff ? Color.text3 : Color(hex: 0x9a9a9a))
                    }
                }
            }
            .padding(.vertical, 11)
            .padding(.horizontal, 16)
            .frame(minHeight: hasLine ? 66 : 54)
            .overlay(alignment: .top) {
                if !isFirst { Rectangle().fill(Color.hair).frame(height: 1).padding(.leading, Self.text) }
            }
        }
        .buttonStyle(SurfaceButton())
    }

    @ViewBuilder private var mark: some View {
        if let place = session.movedTo {
            Icon(model.home.devices.first { $0.name == place }?.icon ?? .desktop, size: 20).foregroundStyle(Color.text3)
        } else if isOff {
            StatusMark(kind: session.mark == .running ? .idle : session.mark.kind).grayscale(1).compositingGroup().opacity(0.6)
        } else if session.mark == .running {
            WorkRing(plan: session.plan)
        } else {
            StatusMark(kind: session.mark.kind)
        }
    }
}

private extension HomeSession {
    /// What it does or how it ended; the marks beside it already say that it works or has finished.
    var words: String? {
        if let movedTo { return "Moved to \(movedTo)" }
        guard let line, line != "Working" else {
            return plan.map { "\($0.done) of \($0.steps) steps done" }
        }
        if group == .quiet, line == "Finished" { return nil }
        if mark == .finished, line.hasPrefix("Finished: ") { return String(line.dropFirst(10)).leading }
        return line
    }

    /// The same of a session whose device is off, after its project.
    var lastWords: String? {
        let was = movedTo != nil ? words : mark == .running ? "Was working" : mark == .needsYou ? "Needs you" : words
        return [project, was ?? ""].onOneLine
    }

    func words(after project: String) -> String? { [project, words ?? ""].onOneLine }
}

private extension [String] {
    /// What there is of it on one line.
    var onOneLine: String? {
        let parts = filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

/// How far a session is through its plan. Without a plan a short arc goes round.
private struct WorkRing: View {
    let plan: PlanProgress?
    @State private var turns = false
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        ZStack {
            Circle().stroke(Color(hex: 0x3a3a3a), lineWidth: 3)
            if let plan {
                arc(Double(plan.done) / Double(max(plan.steps, 1)))
                    .rotationEffect(.degrees(-90))
                    .animation(still ? nil : .glide, value: plan.done)
            } else if !still {
                arc(0.18)
                    .rotationEffect(.degrees(turns ? 270 : -90))
                    .animation(.linear(duration: 5).repeatForever(autoreverses: false), value: turns)
                    .onAppear { turns = true }
            }
            Star(centre: CGPoint(x: 8, y: 8), reach: 8).fill(Color.frost).frame(width: 14, height: 14)
        }
        .frame(width: 29, height: 29)
        .accessibilityElement()
        .accessibilityLabel("Running")
        .accessibilityValue(plan.map { "\($0.done) of \($0.steps) steps done" } ?? "")
    }

    private func arc(_ part: Double) -> some View {
        Circle().trim(from: 0, to: min(part, 1)).stroke(Color.frost, style: StrokeStyle(lineWidth: 3, lineCap: .round))
    }
}

private struct PullBadge: View {
    let pull: PullMark
    let isOff: Bool
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        HStack(spacing: 3) {
            Icon(icon, size: 14)
                .phaseAnimator(pull.state == .checking && !still && !isOff ? [1, 0.4] : [1]) { mark, light in
                    mark.opacity(light)
                } animation: { _ in .easeInOut(duration: 0.9) }
            Text("#\(pull.number)").monospacedDigit()
        }
        .type(13.5)
        .foregroundStyle(isOff ? Color.text3 : color)
        .fixedSize()
        .accessibilityElement()
        .accessibilityLabel("Pull request \(pull.number), \(words)")
    }

    private var icon: IconName {
        switch pull.state {
        case .merged: .merged
        case .failed: .pullFailed
        case .checking, .passed, .open, .closed: .pull
        }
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
