import FeresaLink
import SwiftUI

extension [TermLine] {
    /// In the colours the PC gives, one paragraph a line.
    var words: AttributedString {
        var all = AttributedString()
        for (index, line) in enumerated() {
            if index > 0 { all += AttributedString("\n") }
            for run in line.runs { all += run.words }
        }
        return all
    }

    var plain: String {
        map { line in line.runs.map(\.text).joined() }.joined(separator: "\n")
    }
}

extension TermLine {
    var length: Int { runs.reduce(0) { $0 + Output.length($1.text) } }

    /// Its last letters.
    func tail(_ letters: Int) -> TermLine {
        var left = letters
        var kept: [TermRun] = []
        for var run in runs.reversed() where left > 0 {
            run.text = String(run.text.suffix(left))
            left -= run.text.count
            kept.insert(run, at: 0)
        }
        return TermLine(runs: kept)
    }

    /// In parts that can each be laid out at once.
    var parts: [TermLine] {
        guard length > 4_000 else { return [self] }
        return runs.flatMap { run in
            var (rest, parts) = (Substring(run.text), [TermLine]())
            while !rest.isEmpty {
                var part = run
                part.text = String(rest.prefix(2_000))
                rest = rest.dropFirst(2_000)
                parts.append(TermLine(runs: [part]))
            }
            return parts
        }
    }
}

private extension TermRun {
    var words: AttributedString {
        var words = AttributedString(text)
        if let color { words.foregroundColor = Color(hex: color) }
        if let behind { words.backgroundColor = Color(hex: behind) }
        if dim { words.foregroundColor = (color.map { Color(hex: $0) } ?? .text2).opacity(0.65) }
        var intent: InlinePresentationIntent = []
        if bold { intent.insert(.stronglyEmphasized) }
        if italic { intent.insert(.emphasized) }
        if !intent.isEmpty { words.inlinePresentationIntent = intent }
        if underline { words.underlineStyle = .single }
        return words
    }
}

extension Command {
    var runs: Bool { endedMs == nil }
    var failed: Bool { (exitCode ?? 0) != 0 }
    var length: Int { Int(cut) + lines.count }
}

/// How a command stands: its mark, and in words for VoiceOver.
struct CommandMark: View {
    let command: Command

    var body: some View {
        if command.runs {
            StatusMark(kind: .running, size: 18)
        } else if command.failed {
            Icon(.close, size: 18, label: "Failed").foregroundStyle(Color.failed)
        } else if command.exitCode != nil {
            Icon(.check, size: 18, label: "Done").foregroundStyle(Color.added)
        } else {
            Icon(.check, size: 18, label: "Ended").foregroundStyle(Color.text3)
        }
    }
}

struct CommandTime: View {
    let command: Command

    var body: some View {
        Group {
            if let ended = command.endedMs {
                Text(words(until: ended))
            } else {
                TimelineView(.periodic(from: .now, by: 1)) { now in
                    Text(words(until: Int64(now.date.timeIntervalSince1970 * 1000)))
                }
            }
        }
        .type(13.5)
        .monospacedDigit()
        .foregroundStyle(command.failed && !command.runs ? Color.failed : .text3)
        .fixedSize()
    }

    private func words(until end: Int64) -> String {
        let time = Output.time(end - command.startedMs)
        guard let code = command.exitCode, code != 0 else { return time }
        return "exit \(code) · \(time)"
    }
}

/// One command and the end of what it said.
struct CommandCard: View, Equatable {
    private static let rows = 9
    let command: Command
    /// Letters that fit a line of the card.
    let cols: Int
    let live: Bool
    let showAll: (UInt64) -> Void
    let open: (String) -> Void
    let stop: () -> Void

    nonisolated static func == (one: Self, other: Self) -> Bool {
        one.command == other.command && one.cols == other.cols && one.live == other.live
    }

    private var shown: ArraySlice<TermLine> {
        // What is left blank at the end says nothing.
        let end = command.lines.lastIndex { !$0.runs.allSatisfy { $0.text.allSatisfy(\.isWhitespace) } }
        let lines = command.lines[...(end ?? -1)]
        let lengths = lines.map(\.length)
        return lines[Output.fold(lengths, cols: cols, most: Self.rows)...]
    }

    var body: some View {
        let shown = shown
        // One line can be as long as a whole file.
        let most = cols * Self.rows
        let long = shown.last.map { $0.length > most } ?? false
        let lines = long ? shown.dropLast() + shown.suffix(1).map { $0.tail(most) } : Array(shown)
        let hidden = Int(command.cut) + shown.startIndex > 0 || long
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                CommandMark(command: command)
                Text(command.text.isEmpty ? "Started on the PC" : command.text)
                    .type(15, .semibold, .monospaced)
                    .foregroundStyle(Color.text1)
                    .lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
                CommandTime(command: command)
            }
            .padding(.vertical, 14)
            .copies(command.text, radius: 14, selects: .output(command, line: nil))
            .accessibilityElement(children: .combine)
            if hidden {
                Button { showAll(command.number) } label: {
                    HStack(spacing: 5) {
                        Text(command.length > 1 ? "Show all \(command.length) lines" : "Show the whole line")
                        Icon(.chevron, size: 14)
                    }
                    .type(14.5, .medium)
                    .foregroundStyle(Color.frost)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .padding(.top, -10)
            }
            if !lines.isEmpty {
                Text(lines.words)
                    .type(14, .regular, .monospaced)
                    .lineSpacing(3)
                    .foregroundStyle(Color.text2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.bottom, 14)
                    .copies(command.lines.plain, radius: 14, selects: .output(command, line: shown.endIndex - 1))
            }
            if command.runs, live {
                HStack(spacing: 10) {
                    if let page = command.page {
                        Button("Open page") { open(page) }.buttonStyle(PillButton(main: true))
                    }
                    Button("Stop", action: stop).buttonStyle(PillButton())
                        .accessibilityHint("Ends the command, like Ctrl and C")
                }
                .padding(.bottom, 14)
            }
        }
        .padding(.horizontal, 16)
        .background(Color.surface, in: .rect(cornerRadius: 22, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 22, style: .continuous).strokeBorder(Color.hair) }
    }
}

/// Everything a command said, of which only the lines in sight are built.
struct CommandOutput: View {
    let command: Command
    @Environment(\.dismiss) private var dismiss

    private struct Part {
        /// The line it is from.
        let line: Int
        let words: TermLine
    }

    private var parts: [Part] {
        command.lines.enumerated().flatMap { at, line in line.parts.map { Part(line: at, words: $0) } }
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 3) {
                if command.cut > 0 {
                    Text("The first \(command.cut) lines are no longer kept.")
                        .type(14).foregroundStyle(Color.text3).padding(.bottom, 8)
                }
                ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                    Text(part.words.runs.isEmpty ? AttributedString(" ") : [part.words].words)
                        .type(14, .regular, .monospaced)
                        .foregroundStyle(Color.text2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .copies([command.lines[part.line]].plain, radius: 8, selects: .output(command, line: part.line))
                }
            }
            .padding(.horizontal, 20)
            .padding(.bottom, 24)
        }
        .defaultScrollAnchor(.bottom)
        .safeAreaInset(edge: .top, spacing: 0) {
            HStack(spacing: 10) {
                CommandMark(command: command)
                Text(command.text).type(16, .semibold, .monospaced).foregroundStyle(Color.text1).lineLimit(1)
                Spacer(minLength: 4)
                Button { UIPasteboard.general.string = command.lines.plain } label: { Icon(.copy, size: 20) }
                    .buttonStyle(RoundButton()).accessibilityLabel("Copy all")
                Button { dismiss() } label: { Icon(.close, size: 20) }
                    .buttonStyle(RoundButton()).accessibilityLabel("Close")
            }
            .padding(.horizontal, 20)
            .padding(.top, 20)
            .padding(.bottom, 10)
            .background(Color.sheet)
        }
        .selectsText()
        .presentationBackground(Color.sheet)
        .presentationDragIndicator(.visible)
    }
}
