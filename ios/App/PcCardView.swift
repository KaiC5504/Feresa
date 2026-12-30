import FeresaLink
import SwiftUI

/// What only the PC decides, to read here in full.
struct PcCardView: View {
    let card: PcCard
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                if let mark { Icon(mark, size: 19) }
                Text(isIssue ? card.title : card.label).type(17, .semibold)
            }
            .accessibilityAddTraits(.isHeader)
            if let under { Text(under).type(15.5).foregroundStyle(Color.text2).padding(.top, 6) }
            if !card.text.isEmpty { words.padding(.top, 6) }
            if !lines.isEmpty { list.padding(.top, card.kind == .folders ? 12 : 8) }
            if !card.note.isEmpty {
                Rectangle().fill(Color.hair).frame(height: 1).padding(.vertical, 12)
                Text(card.note).type(14.5).foregroundStyle(Color.text3)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .surface(line: .hair2)
    }

    private var mark: IconName? {
        switch card.kind {
        case .draftIssue: .draft
        case .issueBatch: .batch
        case .safeToRemove: .check
        case .folders: .folder
        case .skill: .skill
        case .notSafe, .other: nil
        }
    }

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
