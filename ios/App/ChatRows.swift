import FeresaLink
import SwiftUI

extension Row {
    var isMessage: Bool { if case .you = body { true } else { false } }
}

enum TurnBack { case rewind, fork, forkSession }

/// What a press and hold on a message or a reply can offer now.
struct Can: Equatable {
    var rewind = false, fork = false, forkSession = false

    init(_ about: About?, away: Bool) {
        guard let about, !away else { return }
        (rewind, fork, forkSession) = (about.canRewind, about.canFork, about.canForkSession)
    }
}

struct LineView: View, Equatable {
    let line: Line
    let thread: String
    let can: Can
    let toggle: () -> Void
    let turnBack: (Row, TurnBack) -> Void

    static func == (one: Self, other: Self) -> Bool {
        one.line == other.line && one.thread == other.thread && one.can == other.can
    }

    var body: some View {
        switch line {
        case .turn(_, let turn): TurnLine(turn: turn, toggle: toggle)
        case .row(let row, let mark, let canFork):
            VStack(alignment: .leading, spacing: 14) {
                if let mark { AnswerLine(id: row.id, mark: mark) }
                RowView(row: row, thread: thread, can: can, canFork: canFork, turnBack: { turnBack(row, $0) })
            }
        }
    }
}

private struct RowView: View {
    let row: Row
    let thread: String
    let can: Can
    /// The reply is one another chat can go on from.
    let canFork: Bool
    let turnBack: (TurnBack) -> Void
    @Environment(Model.self) private var model

    var body: some View {
        switch row.body {
        case .you(let text, let pictures, let pictureIds, let files, let queued, let given, _):
            YouRow(
                id: row.id, text: text, pictures: Int(pictures), links: pictureIds.map { PictureLink(thread: thread, id: $0) },
                files: files, queued: queued, isNext: given || model.sentNow[thread]?.contains(row.id) ?? false,
                away: model.isAway(thread), sendNow: { Task { await model.sendNow(row.id, in: thread) } },
                rewind: can.rewind && !queued ? { turnBack(.rewind) } : nil)
        case .reply(let text, _, _):
            MarkdownText(text: text) {
                if canFork, can.fork {
                    MenuLine("Fork to a new chat", "Same session, same files", .chat) { turnBack(.fork) }
                    if can.forkSession {
                        MenuLine("Fork to a new session", "A worktree of its own", .branch) {
                            turnBack(.forkSession)
                        }
                    }
                }
            }
        case .steps(let steps): StepsRow(title: row.title, steps: steps)
        case .ask(let ask):
            if let answers = ask.answerLine { AnsweredRow(ask: ask, answers: answers) } else { AskCard(ask: ask) }
        case .notice(_, _, .compaction, let compacted?):
            Label(compactedWords(compacted: compacted), icon: .fold, size: 18)
                .type(15).monospacedDigit().foregroundStyle(Color.text3)
        case .notice(let text, let error, _, _):
            Text(text).type(15).foregroundStyle(error ? Color.failed : .text3)
        case .card(let card): PcCardView(card: card, item: row.id, thread: thread)
        case .unknown: Text(row.title).type(15).foregroundStyle(Color.text3)
        }
    }
}

private struct MenuLine: View {
    let title: String
    let detail: String
    let icon: IconName
    let action: () -> Void

    init(_ title: String, _ detail: String, _ icon: IconName, action: @escaping () -> Void) {
        (self.title, self.detail, self.icon, self.action) = (title, detail, icon, action)
    }

    var body: some View {
        Button(action: action) {
            Text(title)
            Text(detail)
            Image(menu: icon)
        }
    }
}

/// A question that has its answer, as one line that opens to the whole of it.
private struct AnsweredRow: View {
    let ask: Ask
    let answers: String
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.glide) { open.toggle() } } label: {
                HStack(spacing: 9) {
                    Icon(.question, size: 17)
                    Text(answers).lineLimit(1)
                    Icon(.chevron, size: 16)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .frame(minHeight: 28)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "Open" : "Closed")
            if open { AskCard(ask: ask).foregroundStyle(Color.text1).transition(.opacity) }
        }
        .type(15)
        .foregroundStyle(Color.text3)
    }
}

private extension Ask {
    /// Each question's topic and what was answered, once it is.
    var answerLine: String? {
        guard case .question(let prompts, let answers?) = kind, state != .pending, state != .expired else { return nil }
        return zip(prompts, answers).map { prompt, given in
            let topic = prompt.header.isEmpty ? prompt.question : prompt.header
            return "\(topic): \(given.joined(separator: ", "))"
        }
        .joined(separator: " · ")
    }
}

struct RetryButton: View {
    let thread: String
    @Environment(Model.self) private var model
    @State private var going = false

    var body: some View {
        Button(going ? "Retrying…" : "Retry") {
            going = true
            Task {
                await model.act(thread) { try await $0.retry(threadId: thread) }
                going = false
            }
        }
        .buttonStyle(PillButton())
        .frame(width: 130)
        .disabled(going || model.isAway(thread))
    }
}

private struct YouRow: View {
    let id: String
    let text: String
    let pictures: Int
    let links: [PictureLink]
    let files: [String]
    let queued: Bool
    /// The agent has it already, and reads it after its next step.
    let isNext: Bool
    /// Its device can't be reached.
    let away: Bool
    let sendNow: () -> Void
    let rewind: (() -> Void)?

    /// All the files of a message from this phone are videos it has the stills of.
    private var showsVideos: Bool { !files.isEmpty && files.indices.allSatisfy { Stills.of(id, $0).still != nil } }

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            if !links.isEmpty { PictureLines(links: links).contextMenu { rewindButton } }
            if !text.isEmpty { Bubble(text: text) { rewindButton } }
            if showsVideos { VideoLines(message: id, count: files.count).contextMenu { rewindButton } }
            ForEach(Array((showsVideos ? [] : files).enumerated()), id: \.offset) { _, file in
                Label(String(file.split(whereSeparator: { "/\\".contains($0) }).last ?? ""), icon: .file, size: 17)
                    .contextMenu { rewindButton }
            }
            // A PC with an older Feresa tells only how many there are.
            if links.isEmpty, pictures > 0 { Label(pictures == 1 ? "1 picture" : "\(pictures) pictures", icon: .image, size: 17) }
            if queued {
                Text(isNext ? "Claude reads this next" : "Waiting for its turn")
                if !isNext { Button("Send now", action: sendNow).buttonStyle(LineButton()).disabled(away) }
            }
        }
        .type(14)
        .foregroundStyle(Color.text3)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.leading, 60)
    }

    @ViewBuilder private var rewindButton: some View {
        if let rewind { Button("Rewind…", menu: .rewind) { rewind() } }
    }
}

private struct StepsRow: View {
    let title: String
    let steps: [Step]
    @State private var open = false

    private var icon: IconName { (StepKind.counted.first { kind in steps.contains { $0.kind == kind } } ?? .thought).icon }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.glide) { open.toggle() } } label: {
                HStack(spacing: 9) {
                    Icon(icon, size: 17)
                    Text(title).lineLimit(2).multilineTextAlignment(.leading)
                    Icon(.chevron, size: 16)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .frame(minHeight: 28)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "Open" : "Closed")
            if open {
                VStack(alignment: .leading, spacing: 9) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Icon(step.kind.icon, size: 15)
                                Text(step.title).foregroundStyle(step.state == .failed ? Color.failed : .text2)
                                if step.state == .held { Text("Held").type(13.5) }
                                if step.state == .background { Text("Still running").type(13.5) }
                            }
                            if let detail = step.detail {
                                Text(detail).type(13, .regular, .monospaced).lineLimit(3).padding(.leading, 23)
                            }
                        }
                    }
                }
                .padding(.leading, 26)
                .transition(.opacity)
            }
        }
        .type(15)
        .foregroundStyle(Color.text3)
    }
}

private extension StepKind {
    /// In the order the PC counts them, whose first gives a row of steps its icon (`TALLIES` in `chat/runs.ts`).
    static let counted: [StepKind] = [.command, .read, .edit, .write, .search, .web, .mcp, .other, .agent, .plan]

    var icon: IconName {
        switch self {
        case .thought: .bulb
        case .command: .terminal
        case .read: .file
        case .edit, .write: .edit
        case .search: .find
        case .web: .web
        case .agent: .agents
        case .plan: .check
        case .mcp: .plug
        case .other: .tool
        }
    }
}
