import FeresaLink
import SwiftUI
import UIKit

extension View {
    /// Copied whole with a press and hold.
    func copies(
        _ text: @autoclosure @escaping () -> String, radius: CGFloat = 12, selects: SelectableText.Kind? = nil
    ) -> some View {
        copies(text(), radius: radius, selects: selects) { EmptyView() }
    }

    /// With more that can be done with it below Select text, which opens the text itself unless `selects` says what.
    func copies(
        _ text: @autoclosure @escaping () -> String, radius: CGFloat = 12, selects: SelectableText.Kind? = nil,
        @ViewBuilder more: () -> some View
    ) -> some View {
        modifier(Copies(text: text, radius: radius, selects: selects, more: more()))
    }
}

private struct Copies<More: View>: ViewModifier {
    let text: () -> String
    let radius: CGFloat
    let selects: SelectableText.Kind?
    let more: More
    @Environment(Selecting.self) private var selecting: Selecting?

    func body(content: Content) -> some View {
        content
            .contentShape(.contextMenuPreview, .rect(cornerRadius: radius, style: .continuous))
            .contextMenu {
                Button("Copy", menu: .copy) { UIPasteboard.general.string = text() }
                if let selecting {
                    Button("Select text", menu: .pick) { selecting.shown = SelectableText(kind: selects ?? .plain(text())) }
                }
                more
            }
    }
}

/// What a press and hold opens to select a part of, as it was at that moment.
struct SelectableText: Identifiable {
    enum Kind {
        case plain(String)
        case markdown(String)
        /// A command and what it said, with one of the lines in sight.
        case output(Command, line: Int?)
    }

    let id = UUID()
    let kind: Kind
}

@Observable final class Selecting {
    var shown: SelectableText?
}

extension View {
    /// Shows the sheet for "Select text" in the menus within. A sheet needs its own, as it covers the page's.
    func selectsText() -> some View { modifier(SelectsText()) }
}

private struct SelectsText: ViewModifier {
    @State private var selecting = Selecting()
    @Environment(Model.self) private var model

    func body(content: Content) -> some View {
        content
            .environment(selecting)
            .sheet(item: $selecting.shown) { SelectTextPage(text: $0) }
            // It would stand over the cover, and over what waits.
            .onChange(of: model.lock.covers || model.asking != nil) { _, covered in if covered { selecting.shown = nil } }
    }
}

private struct SelectTextPage: View {
    let text: SelectableText
    @Environment(\.dismiss) private var dismiss
    @State private var copied = 0
    @State private var says = false

    var body: some View {
        NavigationStack {
            GeometryReader { room in
                if room.size.width > 0 { SelectablePane(text: text, width: room.size.width) }
            }
            .ignoresSafeArea()
            .background(Color.surface.ignoresSafeArea())
            .navigationTitle("Select text")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { Button("Done") { dismiss() } }
                ToolbarItem(placement: .topBarTrailing) {
                    Button(says ? "Copied" : "Copy all") {
                        UIPasteboard.general.string = Words.plain(Words(text, width: 0).all)
                        copied += 1
                    }
                }
            }
        }
        .tint(Color.text1)
        .foregroundStyle(Color.text1)
        .presentationBackground(Color.surface)
        .presentationDragIndicator(.visible)
        .task(id: copied) {
            guard copied > 0 else { return }
            says = true
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { says = false }
        }
    }
}

private struct SelectablePane: UIViewRepresentable {
    private static let inset = UIEdgeInsets(top: 14, left: 20, bottom: 32, right: 20)
    let text: SelectableText
    let width: CGFloat

    func makeCoordinator() -> Backs { Backs() }

    func makeUIView(context: Context) -> SelectableView {
        let view = SelectableView()
        view.isEditable = false
        view.backgroundColor = .clear
        view.textContainerInset = Self.inset
        view.textContainer.lineFragmentPadding = 0
        view.alwaysBounceVertical = true
        view.tintColor = UIColor(Color.frost)
        view.linkTextAttributes = [.foregroundColor: UIColor(Color.frost)]
        view.accessibilityIdentifier = "select-text"
        view.textLayoutManager?.delegate = context.coordinator
        let words = Words(text, width: width - Self.inset.left - Self.inset.right)
        view.attributedText = words.all
        view.start = words.start
        return view
    }

    // A new text would lose the selection.
    func updateUIView(_ view: SelectableView, context: Context) {}
}

private final class SelectableView: UITextView {
    /// What is in sight at first, when it isn't the top.
    var start: NSRange?

    /// UIKit would add the look, and light words on white paper can't be read.
    override func copy(_ sender: Any?) {
        UIPasteboard.general.string = Words.plain(textStorage.attributedSubstring(from: selectedRange))
    }

    /// UIKit offers Select All only while nothing is selected.
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(selectAll(_:)) { return selectedRange.length < textStorage.length }
        return super.canPerformAction(action, withSender: sender)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let start, window != nil, bounds.height > 0 else { return }
        self.start = nil
        // Heights that are only guessed would put it elsewhere.
        if let layout = textLayoutManager { layout.ensureLayout(for: layout.documentRange) }
        scrollRangeToVisible(start)
    }
}

// MARK: What is drawn behind the letters

private nonisolated struct Back: OptionSet {
    static let key = NSAttributedString.Key("back")
    let rawValue: Int
    static let code = Back(rawValue: 1)
    static let codeStart = Back(rawValue: 2)
    static let codeEnd = Back(rawValue: 4)
    static let quote = Back(rawValue: 8)
    static let rule = Back(rawValue: 16)
    static let row = Back(rawValue: 32)
}

private nonisolated final class Backs: NSObject, NSTextLayoutManagerDelegate {
    func textLayoutManager(
        _ manager: NSTextLayoutManager, textLayoutFragmentFor location: any NSTextLocation, in element: NSTextElement
    ) -> NSTextLayoutFragment {
        let words = (element as? NSTextParagraph)?.attributedString
        guard let words, words.length > 0, let back = words.attribute(Back.key, at: 0, effectiveRange: nil) as? Int else {
            return NSTextLayoutFragment(textElement: element, range: element.elementRange)
        }
        let fragment = BackedFragment(textElement: element, range: element.elementRange)
        fragment.back = Back(rawValue: back)
        return fragment
    }
}

private nonisolated final class BackedFragment: NSTextLayoutFragment {
    var back: Back = []

    /// The paragraph over the whole width of the text.
    private var room: CGRect {
        let frame = layoutFragmentFrame
        let width = textLayoutManager?.textContainer?.size.width ?? frame.width
        return CGRect(x: -frame.minX, y: 0, width: width, height: frame.height)
    }

    override var renderingSurfaceBounds: CGRect { super.renderingSurfaceBounds.union(room.insetBy(dx: 0, dy: -1)) }

    override func draw(at point: CGPoint, in context: CGContext) {
        var room = room.offsetBy(dx: point.x, dy: point.y)
        func fill(_ rect: CGRect, _ color: Color) {
            context.setFillColor(UIColor(color).cgColor)
            context.fill(rect)
        }
        context.saveGState()
        if back.contains(.quote) {
            fill(CGRect(x: room.minX, y: room.minY, width: 3, height: room.height), .hair2)
            room = room.divided(atDistance: 14, from: .minXEdge).remainder
        }
        if back.contains(.code) {
            var corners: UIRectCorner = []
            if back.contains(.codeStart) { corners.formUnion([.topLeft, .topRight]) }
            if back.contains(.codeEnd) { corners.formUnion([.bottomLeft, .bottomRight]) }
            let path = UIBezierPath(roundedRect: room, byRoundingCorners: corners, cornerRadii: CGSize(width: 12, height: 12))
            context.setFillColor(Words.code.cgColor)
            context.addPath(path.cgPath)
            context.fillPath()
        }
        if back.contains(.rule) { fill(CGRect(x: room.minX, y: room.midY, width: room.width, height: 1), .hair2) }
        if back.contains(.row) { fill(CGRect(x: room.minX, y: room.maxY - 5, width: room.width, height: 1), .hair) }
        context.restoreGState()
        super.draw(at: point, in: context)
    }
}

// MARK: The text

/// A message as one text. Its look is in attributes alone, so that what is copied is what was written.
private struct Words {
    // What marks the selection lies below these, so both let it through. Over the sheet they look as in the chat.
    nonisolated static let code = UIColor(white: 0, alpha: 0.48)
    /// On a line break that is a tab in what is copied.
    private static let tab = NSAttributedString.Key("tab")
    private static let raised = UIColor(white: 1, alpha: 0.055)

    let all = NSMutableAttributedString()
    private(set) var start: NSRange?
    /// Where the letters of the list item above begin.
    private var hang: CGFloat = 0
    private let width: CGFloat

    init(_ text: SelectableText, width: CGFloat) {
        self.width = width
        switch text.kind {
        case .plain(let words): add(words, Self.font(16), .text1, Self.style(Self.font(16)))
        case .markdown(let words):
            let blocks = MarkdownBlock.read(words)
            for (at, block) in blocks.enumerated() {
                let next = at + 1 < blocks.count ? blocks[at + 1] : nil
                add(block, tight: next.map { block.isItem && $0.isItem } ?? false)
                guard let next else { break }
                if block.kind != .rule { end() }
                if !(block.isItem && next.isItem) { gap(quoted: block.quoted && next.quoted) }
            }
        case .output(let command, let line): add(command, line: line)
        }
    }

    /// What is copied: a table has its tabs, also one whose cells stand below each other here.
    static func plain(_ words: NSAttributedString) -> String {
        let copy = NSMutableAttributedString(attributedString: words)
        words.enumerateAttribute(tab, in: NSRange(location: 0, length: words.length)) { found, range, _ in
            if found != nil { copy.mutableString.replaceCharacters(in: range, with: String(repeating: "\t", count: range.length)) }
        }
        return copy.string
    }

    private static func font(
        _ size: CGFloat, _ weight: UIFont.Weight = .regular, mono: Bool = false, italic: Bool = false
    ) -> UIFont {
        var font = mono ? UIFont.monospacedSystemFont(ofSize: size, weight: weight) : .systemFont(ofSize: size, weight: weight)
        if italic, let slanted = font.fontDescriptor.withSymbolicTraits(font.fontDescriptor.symbolicTraits.union(.traitItalic)) {
            font = UIFont(descriptor: slanted, size: size)
        }
        return UIFontMetrics.default.scaledFont(for: font)
    }

    private static func style(
        _ font: UIFont, first: CGFloat = 0, indent: CGFloat = 0, spacing: CGFloat = 3, after: CGFloat = 0
    ) -> NSMutableParagraphStyle {
        let style = NSMutableParagraphStyle()
        (style.firstLineHeadIndent, style.headIndent) = (first, indent)
        (style.lineSpacing, style.paragraphSpacing) = (spacing, after)
        // On whole points the lines of a code block meet without a seam.
        style.minimumLineHeight = ceil(font.lineHeight)
        return style
    }

    private func add(_ text: String, _ font: UIFont, _ color: Color, _ style: NSParagraphStyle, _ back: Back = []) {
        var look: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: UIColor(color), .paragraphStyle: style]
        if !back.isEmpty { look[Back.key] = back.rawValue }
        all.append(NSAttributedString(string: text, attributes: look))
    }

    /// Ends the paragraph in its own look.
    private func end() {
        guard all.length > 0 else { return }
        var look = all.attributes(at: all.length - 1, effectiveRange: nil)
        look[Self.tab] = nil
        all.append(NSAttributedString(string: "\n", attributes: look))
    }

    /// An empty line, as low as the room between two blocks in the chat.
    private func gap(quoted: Bool) {
        let font = Self.font(10)
        add("\n", font, .text1, Self.style(font, spacing: 0), quoted ? .quote : [])
    }

    private mutating func add(_ block: MarkdownBlock, tight: Bool) {
        let color: Color = block.quoted ? .text2 : .text1
        let back: Back = block.quoted ? .quote : []
        let side = CGFloat(max(0, block.depth - 1)) * 18 + (block.quoted ? 14 : 0)
        switch block.kind {
        case .paragraph: add(inline(block.text, 16, color: color), Self.style(Self.font(16), first: side, indent: side), back)
        case .heading(let level):
            let size: CGFloat = level == 1 ? 21 : level == 2 ? 19 : 17
            let style = Self.style(Self.font(size, .semibold), first: side, indent: side)
            style.paragraphSpacingBefore = 4
            add(inline(block.text, size, .semibold, color: color), style, back)
        case .rule: add("\n", Self.font(8), color, Self.style(Self.font(8), spacing: 0), back.union(.rule))
        case .item(let marker):
            let words = NSMutableAttributedString()
            if let marker {
                // Spaces, so that a copied list keeps its levels.
                let mark = String(repeating: "    ", count: max(0, block.depth - 1)) + marker
                words.append(NSAttributedString(string: mark, attributes: [
                    .font: UIFontMetrics.default.scaledFont(for: .monospacedDigitSystemFont(ofSize: 16, weight: .regular)),
                    .foregroundColor: UIColor(Color.text3),
                ]))
                words.append(NSAttributedString(string: " ", attributes: [.font: Self.font(16), .kern: 5]))
                hang = ceil(words.size().width) + (block.quoted ? 14 : 0)
            }
            words.append(inline(block.text, 16, color: color))
            let first = marker == nil ? hang : block.quoted ? 14 : 0
            add(words, Self.style(Self.font(16), first: first, indent: hang, after: tight ? 12 : 0), back)
        case .code:
            let lines = String(block.text.characters).trimmingCharacters(in: .newlines).components(separatedBy: "\n")
            let font = Self.font(13.5, mono: true)
            for (at, line) in lines.enumerated() {
                let style = Self.style(font, first: side + 16, indent: side + 16, spacing: 4)
                style.tailIndent = -16
                var back = back.union(.code)
                if at == 0 { (style.paragraphSpacingBefore, back) = (12, back.union(.codeStart)) }
                if at == lines.count - 1 { (style.paragraphSpacing, back) = (12, back.union(.codeEnd)) }
                add(line + (at < lines.count - 1 ? "\n" : ""), font, Color(hex: 0xdddddd), style, back)
            }
        case .table(let rows): add(rows, side: side, color: color, back)
        }
    }

    /// Paragraphs of one block. A line break within it goes on where the first line's letters began.
    private func add(_ words: NSAttributedString, _ style: NSParagraphStyle, _ back: Back) {
        let words = NSMutableAttributedString(attributedString: words)
        let whole = NSRange(location: 0, length: words.length)
        words.addAttribute(.paragraphStyle, value: style, range: whole)
        if !back.isEmpty { words.addAttribute(Back.key, value: back.rawValue, range: whole) }
        let broken = (words.string as NSString).range(of: "\n")
        if broken.location != NSNotFound, let rest = style.mutableCopy() as? NSMutableParagraphStyle {
            rest.firstLineHeadIndent = rest.headIndent
            let from = broken.upperBound
            words.addAttribute(.paragraphStyle, value: rest, range: NSRange(location: from, length: words.length - from))
        }
        all.append(words)
    }

    private func inline(
        _ text: AttributedString, _ size: CGFloat, _ weight: UIFont.Weight = .regular, color: Color
    ) -> NSAttributedString {
        let words = NSMutableAttributedString()
        for run in text.runs {
            let intent = run.inlinePresentationIntent ?? []
            let code = intent.contains(.code)
            var look: [NSAttributedString.Key: Any] = [
                .font: Self.font(
                    code ? size * 14.5 / 16 : size, intent.contains(.stronglyEmphasized) ? .semibold : weight, mono: code,
                    italic: intent.contains(.emphasized)),
                .foregroundColor: UIColor(color),
            ]
            if code { look[.backgroundColor] = Self.raised }
            if intent.contains(.strikethrough) { look[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if let link = run.link { look[.link] = link }
            let plain = String(text[run.range].characters).replacingOccurrences(of: "\u{2028}", with: "\n")
            words.append(NSAttributedString(string: plain, attributes: look))
        }
        return words
    }

    /// Cells with a tab between them, which a spreadsheet takes as columns.
    private func add(_ rows: [[AttributedString]], side: CGFloat, color: Color, _ back: Back) {
        let cells = rows.enumerated().map { at, row in
            row.map { cell in
                let words = NSMutableAttributedString(
                    attributedString: inline(cell, 14.5, at == 0 ? .semibold : .regular, color: color))
                words.mutableString.replaceOccurrences(
                    of: "[\n\t]", with: " ", options: .regularExpression, range: NSRange(location: 0, length: words.length))
                return words
            }
        }
        var ends: [CGFloat] = []
        for column in 0..<(cells.map(\.count).max() ?? 0) {
            let widest = cells.map { column < $0.count ? ceil($0[column].size().width) : 0 }.max() ?? 0
            ends.append((ends.last ?? side) + widest + 18)
        }
        let last = ends.dropLast().last ?? side
        let stops = ends.dropLast().map { NSTextTab(textAlignment: .left, location: $0) }
        // The last column can wrap within itself. With no room for that, each cell gets a line of its own.
        let fits = (ends.last ?? 0) - 18 <= width || last <= width * 0.6
        let font = Self.font(14.5)
        for (at, row) in cells.enumerated() {
            let isLast = at == cells.count - 1
            let back = isLast ? back : back.union(.row), after: CGFloat = isLast ? 0 : 10
            if fits {
                let style = Self.style(font, first: side, indent: last, after: after)
                style.tabStops = stops
                let words = NSMutableAttributedString()
                for (column, cell) in row.enumerated() {
                    if column > 0 { words.append(NSAttributedString(string: "\t", attributes: [.font: font])) }
                    words.append(cell)
                }
                add(words, style, back)
            } else {
                for (column, cell) in row.enumerated() {
                    let (side, closes) = (column == 0 ? side : side + 16, column == row.count - 1)
                    if !closes { cell.append(NSAttributedString(string: "\n", attributes: [.font: font, Self.tab: true])) }
                    add(cell, Self.style(font, first: side, indent: side, after: closes ? after : 0), closes ? back : back.subtracting(.row))
                }
            }
            if !isLast { end() }
        }
    }

    private mutating func add(_ command: Command, line shown: Int?) {
        let style = Self.style(Self.font(14, mono: true))
        if !command.text.isEmpty {
            add(command.text, Self.font(15, .semibold, mono: true), .text1, style)
            if command.lines.isEmpty { return }
            end()
            gap(quoted: false)
        }
        for (at, line) in command.lines.enumerated() {
            let from = all.length
            for run in line.runs {
                let color = run.color.map { Color(hex: $0) } ?? .text2
                let begins = all.length
                add(run.text, Self.font(14, run.bold ? .semibold : .regular, mono: true, italic: run.italic),
                    run.dim ? color.opacity(0.65) : color, style)
                let range = NSRange(location: begins, length: all.length - begins)
                if let behind = run.behind { all.addAttribute(.backgroundColor, value: UIColor(Color(hex: behind).opacity(0.6)), range: range) }
                if run.underline { all.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: range) }
            }
            if at == shown { start = NSRange(location: from, length: all.length - from) }
            if at < command.lines.count - 1 { add("\n", Self.font(14, mono: true), .text2, style) }
        }
    }
}

private extension MarkdownBlock {
    /// A list item with its mark, which stands close to the one before it.
    var isItem: Bool { if case .item(.some) = kind { true } else { false } }
}
