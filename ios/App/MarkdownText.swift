import SwiftUI

/// Claude's formatted text. Foundation reads the Markdown; this lays out its blocks.
struct MarkdownText: View {
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(Array(MarkdownBlock.read(text).enumerated()), id: \.offset) { _, block in
                BlockView(block: block)
            }
        }
        .type(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .tint(Color.frost)
        .copies(text)
    }
}

struct MarkdownBlock: Equatable {
    enum Kind: Equatable {
        case paragraph
        case heading(Int)
        case code
        case rule
        case item(marker: String?)
        case table(rows: [[AttributedString]])
    }

    var kind: Kind
    var text = AttributedString()
    var depth = 0
    var quoted = false

    static func read(_ markdown: String) -> [MarkdownBlock] {
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .full, failurePolicy: .returnPartiallyParsedIfPossible)
        guard let all = try? AttributedString(markdown: markdown, options: options) else {
            return [MarkdownBlock(kind: .paragraph, text: AttributedString(markdown))]
        }
        var blocks: [MarkdownBlock] = []
        var last: Int?
        var lastItem: Int?
        var table: (id: Int, row: Int, column: Int)?
        for (intent, range) in all.runs[\.presentationIntent] {
            var piece = AttributedString(all[range])
            piece.presentationIntent = nil
            guard let intent, let leaf = intent.components.first else {
                blocks.append(MarkdownBlock(kind: .paragraph, text: piece))
                continue
            }
            if let cell = Cell(intent) {
                add(piece, cell, to: &blocks, table: &table)
                last = nil
                continue
            }
            if last == leaf.identity, !blocks.isEmpty {
                blocks[blocks.count - 1].text += piece
                continue
            }
            last = leaf.identity
            var block = MarkdownBlock(kind: .paragraph, text: piece)
            var item: (id: Int, ordinal: Int)?
            for part in intent.components {
                switch part.kind {
                case .header(let level): block.kind = .heading(level)
                case .codeBlock: block.kind = .code
                case .thematicBreak: block.kind = .rule
                case .blockQuote: block.quoted = true
                case .listItem(let ordinal): if item == nil { item = (part.identity, ordinal) }
                case .orderedList, .unorderedList:
                    block.depth += 1
                    if block.depth == 1, let item, block.kind == .paragraph {
                        let numbered = part.kind == .orderedList
                        // An item's second paragraph lines up under its first, with no mark of its own.
                        block.kind = .item(marker: item.id == lastItem ? nil : numbered ? "\(item.ordinal)." : "•")
                    }
                default: break
                }
            }
            lastItem = item?.id
            blocks.append(block)
        }
        return blocks
    }

    private struct Cell {
        var table = 0, row = 0, column = 0

        init?(_ intent: PresentationIntent) {
            var found = false
            for part in intent.components {
                switch part.kind {
                case .table: table = part.identity; found = true
                case .tableRow(let index): row = index
                case .tableCell(let index): column = index
                default: break
                }
            }
            if !found { return nil }
        }
    }

    private static func add(
        _ piece: AttributedString, _ cell: Cell, to blocks: inout [MarkdownBlock],
        table: inout (id: Int, row: Int, column: Int)?
    ) {
        if table?.id != cell.table { blocks.append(MarkdownBlock(kind: .table(rows: []))) }
        guard case .table(var rows) = blocks[blocks.count - 1].kind else { return }
        if table?.id != cell.table || table?.row != cell.row { rows.append([]) }
        // An empty cell has no run of its own.
        while rows[rows.count - 1].count <= cell.column { rows[rows.count - 1].append(AttributedString()) }
        rows[rows.count - 1][cell.column] += piece
        blocks[blocks.count - 1].kind = .table(rows: rows)
        table = (cell.table, cell.row, cell.column)
    }
}

private struct BlockView: View {
    let block: MarkdownBlock

    var body: some View {
        content
            .padding(.leading, CGFloat(max(0, block.depth - 1)) * 18)
            .padding(.leading, block.quoted ? 14 : 0)
            .overlay(alignment: .leading) {
                if block.quoted { Capsule().fill(Color.hair2).frame(width: 3) }
            }
            .foregroundStyle(block.quoted ? Color.text2 : .text1)
    }

    @ViewBuilder private var content: some View {
        switch block.kind {
        case .paragraph: Text(styled).lineSpacing(3)
        case .heading(let level):
            Text(styled).type(level == 1 ? 21 : level == 2 ? 19 : 17, .semibold)
                .padding(.top, 4)
                .accessibilityAddTraits(.isHeader)
        case .code:
            ScrollView(.horizontal) {
                Text(code)
                    .type(13.5, .regular, .monospaced)
                    .foregroundStyle(Color(hex: 0xdddddd))
                    .padding(12)
            }
            .scrollIndicators(.hidden)
            .background(Color.well, in: .rect(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.hair))
            .copies(code, as: "Copy code")
        case .rule: Rectangle().fill(Color.hair2).frame(height: 1).padding(.vertical, 4)
        case .item(let marker):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(marker ?? "").monospacedDigit().foregroundStyle(Color.text3).frame(minWidth: 14, alignment: .trailing)
                Text(styled).lineSpacing(3)
            }
        case .table(let rows): TableView(rows: rows)
        }
    }

    private var code: String { String(block.text.characters).trimmingCharacters(in: .newlines) }

    private var styled: AttributedString {
        var text = block.text
        for (intent, range) in text.runs[\.inlinePresentationIntent] where intent?.contains(.code) == true {
            text[range].font = .system(size: UIFontMetrics.default.scaledValue(for: 14.5), design: .monospaced)
            text[range].backgroundColor = .raised
        }
        return text
    }
}

private struct TableView: View {
    let rows: [[AttributedString]]

    var body: some View {
        ScrollView(.horizontal) {
            Grid(alignment: .topLeading, horizontalSpacing: 18, verticalSpacing: 9) {
                ForEach(rows.indices, id: \.self) { row in
                    GridRow {
                        ForEach(rows[row].indices, id: \.self) { column in
                            Text(rows[row][column])
                                .fontWeight(row == 0 ? .semibold : .regular)
                                .frame(maxWidth: 240, alignment: .leading)
                        }
                    }
                    if row < rows.count - 1 { Rectangle().fill(Color.hair).frame(height: 1).gridCellUnsizedAxes(.horizontal) }
                }
            }
            .type(14.5)
            .padding(12)
        }
        .scrollIndicators(.hidden)
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.hair2))
    }
}
