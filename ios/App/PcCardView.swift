import FeresaLink
import SwiftUI

/// What Claude put to the owner beside its asks. Only a proposal is decided here.
struct PcCardView: View {
    let card: PcCard
    let item: String
    let thread: String
    @State private var open = false

    var body: some View {
        Group {
            if let proposal = card.proposal {
                ProposalForm(card: card, proposal: proposal, item: item, thread: thread)
            } else {
                written
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .surface(line: .hair2)
    }

    private var written: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                if let mark { Icon(mark, size: 19).foregroundStyle(isPosted ? Color.added : over ? .text3 : .text1) }
                Text(isIssue ? card.title : card.label).type(17, .semibold).foregroundStyle(over ? Color.text3 : .text1)
            }
            .accessibilityAddTraits(.isHeader)
            if let under { Text(under).type(15.5).foregroundStyle(over ? Color.text3 : .text2).padding(.top, 6) }
            if !card.text.isEmpty { words.padding(.top, 6) }
            if !lines.isEmpty { list.padding(.top, card.kind == .folders ? 12 : 8) }
            if !card.note.isEmpty {
                Rectangle().fill(Color.hair).frame(height: 1).padding(.vertical, 12)
                Text(card.note).type(14.5).foregroundStyle(Color.text3)
            }
        }
    }

    private var mark: IconName? {
        switch card.kind {
        case .draftIssue: isPosted ? .issue : .draft
        case .issueBatch: .batch
        case .safeToRemove: .check
        case .folders: .folder
        case .skill: .skill
        case .notSafe, .other: nil
        }
    }

    private var isPosted: Bool { card.kind == .draftIssue && card.state == .done }
    private var over: Bool { card.state == .closed }
    private var isIssue: Bool { card.kind == .draftIssue && !card.title.isEmpty }

    private var under: String? {
        switch card.kind {
        case .draftIssue: ([isIssue ? card.label : nil] + card.lines).compactMap(\.self).joined(separator: ", ")
        // Its lines name each issue.
        case .issueBatch: nil
        default: card.title.isEmpty ? nil : card.title
        }
    }

    private var lines: [String] { card.kind == .draftIssue ? [] : card.lines }

    @ViewBuilder private var words: some View {
        if card.kind != .draftIssue {
            Text(LocalizedStringKey(card.text)).type(15.5).foregroundStyle(Color.text2).tint(Color.frost)
        } else if open {
            VStack(alignment: .leading, spacing: 4) {
                MarkdownText(text: card.text)
                Button("Show less") { withAnimation(.glide) { open = false } }.buttonStyle(LineButton())
            }
        } else {
            Button { withAnimation(.glide) { open = true } } label: {
                Text(plain).type(15.5).foregroundStyle(Color.text3).lineLimit(3).multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityHint("Shows the whole draft")
        }
    }

    /// Its first paragraph, without the marks of Markdown.
    private var plain: String {
        let blocks = MarkdownBlock.read(String(card.text.prefix(1_000)))
        let first = blocks.first { $0.kind == .paragraph } ?? blocks.first
        return first.map { String($0.text.characters) } ?? ""
    }

    @ViewBuilder private var list: some View {
        if card.kind == .folders {
            CommandText(text: lines.joined(separator: "\n"))
        } else {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Icon(card.kind == .safeToRemove ? .check : card.kind == .issueBatch ? .issue : .circle, size: 16)
                            .foregroundStyle(Color.text3)
                        Text(line).type(15.5).foregroundStyle(Color.text2)
                    }
                }
            }
        }
    }
}

/// A command to approve or decline, in the PC's own words.
private struct ProposalForm: View {
    let card: PcCard
    let proposal: Proposal
    let item: String
    let thread: String
    @Environment(Model.self) private var model

    private var open: Bool { card.state == .open }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Icon(.merged, size: 19).foregroundStyle(Color.text3)
                Text(open ? card.title : card.label).type(17, .semibold).foregroundStyle(card.state == .closed ? Color.text3 : .text1)
            }
            .accessibilityAddTraits(.isHeader)
            if open {
                if !proposal.why.isEmpty {
                    Text(proposal.why).type(15.5).foregroundStyle(Color.text2).padding(.top, 6)
                }
                if let now = proposal.now { command(now) }
            }
            command(proposal.new)
            ForEach(Array(card.lines.enumerated()), id: \.offset) { _, line in
                Text(line).type(15.5).foregroundStyle(Color.text2).padding(.top, 8)
            }
            if open, let id = proposal.id {
                buttons(id).padding(.top, 14)
            } else if !card.note.isEmpty {
                AskOutcome(card.note).padding(.top, 12)
            }
        }
    }

    private func command(_ command: CardCommand) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if open, !command.label.isEmpty { Text(command.label).type(14).foregroundStyle(Color.text3) }
            CommandText(text: command.command)
        }
        .padding(.top, 12)
    }

    private func buttons(_ id: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            UnsentLine(item: item, thread: thread)
            if let answer = model.answering[item] {
                AskOutcome(answer == .proposal(id: id, approve: true) ? "Approving…" : "Declining…")
                    .frame(maxWidth: .infinity, minHeight: 52)
            } else {
                Uneven {
                    Button("Decline") { send(.proposal(id: id, approve: false)) }.buttonStyle(WideButton())
                    Button("Approve") { send(.proposal(id: id, approve: true)) }.buttonStyle(WideButton(white: true))
                }
            }
        }
        .disabled(model.isAway(thread))
    }

    private func send(_ answer: Answer) { Task { await model.answer(item, in: thread, answer) } }
}
