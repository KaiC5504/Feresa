import FeresaLink
import SwiftUI

/// A session on Home: how it stands, its name and its project.
struct SessionRow: View {
    /// Where its words begin.
    static let text: CGFloat = 16 + 34 + 14
    let session: HomeSession
    /// Said only where it is not what the others have.
    let device: PairedDevice?
    let isFirst: Bool
    /// Its device is off, so this is how it was.
    var isOff = false
    /// Without it the row stands in the well of its project, which has the name above it.
    var namesProject = true
    @Environment(Model.self) private var model
    @Environment(\.dynamicTypeSize) private var size

    /// Where its words begin in a well.
    static let inWell: CGFloat = 14
    private var hasBin: Bool { session.safeToRemove }
    private var waitLine: String? {
        guard !isOff, session.isWaiting, let waits = session.waits else { return nil }
        return WaitedFor.words(what: waits.what, untilMs: waits.untilMs)
    }
    private var answerWaits: Bool { isOff && model.isAnswered(session) }
    private var standing: Mark { answerWaits ? .idle : session.mark }
    /// A row in a well has one only for what the owner has to know of it.
    private var hasMark: Bool { namesProject || session.movedTo != nil || standing != .idle }

    var body: some View {
        let project = namesProject && !session.project.isEmpty ? session.project : nil
        let waitLine = waitLine
        let hasLine = waitLine != nil || project != nil || device != nil
        Button { model.path.append(.chat(thread: session.threadId)) } label: {
            HStack(spacing: namesProject ? 14 : 10) {
                if hasMark { mark.frame(width: namesProject ? 34 : 20) }
                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(session.title)
                            .type(namesProject ? 17 : 16, !namesProject ? .regular : isOff || session.group == .quiet ? .medium : .semibold)
                            .foregroundStyle(isOff ? Color.text3 : namesProject ? .text1 : Color(hex: 0xd6d6d6))
                            .lineLimit(size.isAccessibilitySize ? 3 : 1)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        if !hasLine, let pull = session.pull { PullBadge(pull: pull, isOff: isOff) }
                        if !hasBin { Ago(ms: session.atMs).type(14).foregroundStyle(Color.text3) }
                    }
                    if hasLine {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            if let waitLine {
                                Text(waitLine).lineLimit(1)
                                    .accessibilityLabel([waitLine, project].compactMap(\.self).joined(separator: ", "))
                            } else if let project {
                                Text(project).lineLimit(size.isAccessibilitySize ? 2 : 1).multilineTextAlignment(.leading)
                            }
                            if let device { DeviceLabel(device: device).fixedSize() }
                            Spacer(minLength: 0)
                            if let pull = session.pull { PullBadge(pull: pull, isOff: isOff) }
                        }
                        .type(15)
                        .foregroundStyle(isOff ? Color.text3 : Color(hex: 0x9a9a9a))
                    }
                    if answerWaits { Text("Your answer waits to be sent").type(15).foregroundStyle(Color.text3) }
                }
            }
            .padding(.vertical, namesProject ? 11 : 8)
            .padding(.leading, namesProject ? 16 : Self.inWell)
            .padding(.trailing, hasBin ? BinButton.width : namesProject ? 16 : 12)
            .frame(minHeight: namesProject ? (hasLine ? 66 : 54) : 48)
            .overlay(alignment: .top) {
                if !isFirst { Rectangle().fill(Color.hair).frame(height: 1).padding(.leading, namesProject ? Self.text : Self.inWell) }
            }
        }
        .buttonStyle(SurfaceButton())
        .accessibilityValue(hasMark ? "" : standing.kind.words)
        .overlay(alignment: .trailing) { if hasBin { BinButton(session: session) } }
    }

    @ViewBuilder private var mark: some View {
        if let place = session.movedTo {
            Icon(model.home.devices.first { $0.name == place }?.icon ?? .desktop, size: 20).foregroundStyle(Color.text3)
                .accessibilityElement()
                .accessibilityLabel("Moved to \(place)")
        } else if namesProject, !session.project.isEmpty {
            SessionFace(session: session, mark: standing, isOff: isOff, isWaiting: waitLine != nil, icon: model.icon(of: session))
        } else if isOff {
            StatusMark(kind: standing == .running ? .idle : standing.kind).grayscale(1).compositingGroup().opacity(0.6)
        } else {
            StatusMark(kind: waitLine == nil ? session.mark.kind : .waiting)
        }
    }
}

/// The project's icon. While an agent works its edge fills with the steps, or a short part of it goes round without any;
/// anything else that is to be seen is a small mark at its corner.
private struct SessionFace: View {
    let session: HomeSession
    let mark: Mark
    let isOff: Bool
    let isWaiting: Bool
    let icon: String?
    @Environment(\.accessibilityReduceMotion) private var still
    private static let size: CGFloat = 34
    private static let line: CGFloat = 2.5
    private static let around = size + 8

    private var works: Bool { mark == .running && !isOff && !isWaiting }

    var body: some View {
        ProjectFace(project: session.project, icon: icon, size: Self.size)
            .grayscale(isOff ? 1 : 0)
            .opacity(isOff ? 0.55 : 1)
            .overlay { if works { edge.frame(width: Self.around, height: Self.around) } }
            .overlay(alignment: .bottomTrailing) {
                if mark != .running, mark != .idle, !isWaiting {
                    StatusMark(kind: mark.kind, size: 13)
                        .grayscale(isOff ? 1 : 0)
                        .frame(width: 20, height: 20)
                        .background(Color.sheet, in: .circle)
                        .offset(x: 6, y: 6)
                }
            }
            .accessibilityElement()
            .accessibilityLabel((isWaiting ? .waiting : isOff && mark == .running ? .idle : mark.kind).words)
            .accessibilityValue(works ? session.plan.map { Steps($0).words } ?? "" : "")
    }

    private var edge: some View {
        let shape = Edge(radius: Self.size * 0.24 + 3)
        return ZStack {
            shape.stroke(Color(hex: 0x3a3a3a), lineWidth: Self.line)
            if let plan = session.plan {
                shape.trim(from: 0, to: Steps(plan).part)
                    .stroke(Color.frost, style: StrokeStyle(lineWidth: Self.line, lineCap: .round))
                    .animation(still ? nil : .glide, value: plan.done)
            } else if !still {
                Turning(shape: shape, side: Self.around - Self.line, line: Self.line)
            }
        }
        .padding(Self.line / 2)
    }
}

/// A view of its own, so that it starts anew each time an agent goes back to work.
private struct Turning: View {
    let shape: Edge
    let side: CGFloat
    let line: CGFloat
    @State private var turns = false

    var body: some View {
        let length = 4 * (side - 2 * shape.radius) + 2 * .pi * shape.radius
        shape
            .stroke(Color.frost, style: StrokeStyle(
                lineWidth: line, lineCap: .round, dash: [length * 0.18, length * 0.82], dashPhase: turns ? -length : 0))
            .animation(.linear(duration: 5).repeatForever(autoreverses: false), value: turns)
            .onAppear { turns = true }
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
