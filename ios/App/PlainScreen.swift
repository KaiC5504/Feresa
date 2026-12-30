import FeresaLink
import SwiftUI
import UIKit

/// A terminal's screen letter by letter: as wide as the phone at first, larger with two fingers.
struct PlainScreen: UIViewRepresentable {
    let screen: TerminalScreen
    let tapped: () -> Void

    func makeUIView(context: Context) -> Pane { Pane() }

    func updateUIView(_ pane: Pane, context: Context) {
        pane.tapped = tapped
        pane.show(screen)
    }

    final class Pane: UIScrollView, UIScrollViewDelegate {
        var tapped: () -> Void = {}
        private static let margin: CGFloat = 6
        private let grid = Grid()
        private var laidOut = CGSize.zero

        init() {
            super.init(frame: .zero)
            delegate = self
            minimumZoomScale = 1
            maximumZoomScale = 3.5
            showsHorizontalScrollIndicator = false
            showsVerticalScrollIndicator = false
            contentInsetAdjustmentBehavior = .never
            backgroundColor = UIColor(Color.code)
            contentInset = UIEdgeInsets(top: 6, left: Self.margin, bottom: 6, right: Self.margin)
            addSubview(grid)
            addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tap)))
            isAccessibilityElement = true
            accessibilityLabel = "The terminal's screen"
            accessibilityHint = "Double tap to type"
            accessibilityTraits = .allowsDirectInteraction
        }

        required init?(coder: NSCoder) { fatalError() }

        func show(_ screen: TerminalScreen) {
            guard screen != grid.screen else { return }
            let sized = screen.cols != grid.screen.cols || screen.rows != grid.screen.rows
            let moved = screen.cursor != grid.screen.cursor
            grid.screen = screen
            grid.setNeedsDisplay()
            accessibilityValue = screen.lines.plain.trimmingCharacters(in: .whitespacesAndNewlines)
            if sized { setNeedsLayout() }
            if sized { laidOut = .zero }
            if moved { followCursor() }
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            guard bounds.size != laidOut, bounds.width > 0 else { return }
            let wider = bounds.width != laidOut.width
            laidOut = bounds.size
            if wider {
                zoomScale = 1
                grid.fit(width: bounds.width - 2 * Self.margin)
                contentSize = grid.bounds.size
                contentOffset = CGPoint(x: -contentInset.left, y: -contentInset.top)
            }
            followCursor()
        }

        /// What is typed stays in sight above the keyboard.
        private func followCursor() {
            guard !isTracking, !isDecelerating, let cursor = grid.cursor else { return }
            scrollRectToVisible(grid.convert(cursor.insetBy(dx: -24, dy: -12), to: self), animated: false)
        }

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { grid }

        func scrollViewDidEndZooming(_ scrollView: UIScrollView, with view: UIView?, atScale scale: CGFloat) {
            grid.contentScaleFactor = traitCollection.displayScale * scale
            grid.setNeedsDisplay()
        }

        @objc private func tap() { tapped() }
    }

    private final class Grid: UIView {
        var screen = TerminalScreen(cols: 80, rows: 24, lines: [], cursor: nil)
        private var cell = CGSize(width: 5, height: 10)
        private var fonts: [UIFont] = []

        init() {
            super.init(frame: .zero)
            isOpaque = true
            backgroundColor = UIColor(Color.code)
        }

        required init?(coder: NSCoder) { fatalError() }

        func fit(width: CGFloat) {
            let wide = width / CGFloat(max(screen.cols, 1))
            let advance = ("0" as NSString).size(withAttributes: [.font: UIFont.monospacedSystemFont(ofSize: 100, weight: .regular)])
            let size = min(100 * wide / advance.width, 15)
            let plain = UIFont.monospacedSystemFont(ofSize: size, weight: .regular)
            fonts = [plain, .monospacedSystemFont(ofSize: size, weight: .bold)]
            cell = CGSize(width: advance.width * size / 100, height: plain.lineHeight)
            let whole = CGSize(width: max(cell.width * CGFloat(screen.cols), width), height: cell.height * CGFloat(screen.rows))
            (bounds, center) = (CGRect(origin: .zero, size: whole), CGPoint(x: whole.width / 2, y: whole.height / 2))
            setNeedsDisplay()
        }

        var cursor: CGRect? {
            screen.cursor.map {
                CGRect(x: CGFloat($0.col) * cell.width, y: CGFloat($0.row) * cell.height, width: cell.width, height: cell.height)
            }
        }

        override func draw(_ rect: CGRect) {
            UIColor(Color.code).setFill()
            UIRectFill(rect)
            guard !fonts.isEmpty else { return }
            for (row, line) in screen.lines.enumerated() {
                let y = CGFloat(row) * cell.height
                guard y < rect.maxY, y + cell.height > rect.minY else { continue }
                var col = 0
                for run in line.runs { col = draw(run, at: col, y: y) }
            }
            if let cursor {
                UIColor(Color.text1).withAlphaComponent(0.55).setFill()
                UIRectFillUsingBlendMode(cursor, .normal)
            }
        }

        private func draw(_ run: TermRun, at start: Int, y: CGFloat) -> Int {
            let letters = Array(run.text)
            let widths = letters.map(Output.width)
            let cols = widths.reduce(0, +)
            if let behind = run.behind {
                UIColor(Color(hex: behind)).setFill()
                UIRectFill(CGRect(
                    x: CGFloat(start) * cell.width, y: y, width: CGFloat(cols) * cell.width, height: cell.height))
            }
            let ink = UIColor(run.color.map { Color(hex: $0) } ?? .text1)
            var look: [NSAttributedString.Key: Any] = [
                .font: fonts[run.bold ? 1 : 0], .foregroundColor: run.dim ? ink.withAlphaComponent(0.6) : ink,
            ]
            if run.underline { look[.underlineStyle] = NSUnderlineStyle.single.rawValue }
            if run.italic { look[.obliqueness] = 0.2 }
            func put(_ text: String, at col: Int) {
                (text as NSString).draw(at: CGPoint(x: CGFloat(col) * cell.width, y: y), withAttributes: look)
            }
            if run.text.utf8.allSatisfy({ $0 < 0x80 }) {
                if run.underline || letters.contains(where: { $0 != " " }) { put(run.text, at: start) }
            } else {
                // Letters from another font are of another width, so each goes to its own place.
                var col = start
                for (letter, width) in zip(letters, widths) {
                    if letter != " " { put(String(letter), at: col) }
                    col += width
                }
            }
            return start + cols
        }
    }
}
