import SwiftUI
import UIKit

/// One of the PC's icons, in a square of `size` points that grows with the text size chosen in iOS. VoiceOver passes
/// it by unless it has a label.
struct Icon: View {
    let name: IconName
    let size: CGFloat
    let label: String?
    @ScaledMetric(relativeTo: .body) private var scale = 1.0

    init(_ name: IconName, size: CGFloat, label: String? = nil) {
        (self.name, self.size, self.label) = (name, size, label)
    }

    var body: some View {
        let side = size * scale
        IconShape(name: name).stroke(style: IconShape.line(side))
            .background { if name.isFilled { IconShape(name: name) } }
            .frame(width: side, height: side)
            // Its middle then stands at the middle of a capital beside it.
            .alignmentGuide(.firstTextBaseline) { $0.height * 0.84 }
            .alignmentGuide(.lastTextBaseline) { $0.height * 0.84 }
            .accessibilityElement()
            .accessibilityLabel(label ?? "")
            .accessibilityHidden(label == nil)
    }
}

private nonisolated struct IconShape: Shape {
    private static let drawings = Dictionary(uniqueKeysWithValues: IconName.allCases.map { ($0, Path(outline: $0.outline)) })

    let name: IconName

    /// The stroke of `Icon.css` on the PC.
    static func line(_ side: CGFloat) -> StrokeStyle {
        StrokeStyle(lineWidth: 2.2 * side / 24, lineCap: .round, lineJoin: .round)
    }

    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 24
        return (Self.drawings[name] ?? Path()).applying(CGAffineTransform(scaleX: unit, y: unit))
    }
}

/// `Icon` means the label's own icon inside an extension of `Label`.
typealias DrawnIcon = Icon

extension Label where Title == Text, Icon == DrawnIcon {
    init(_ title: String, icon: IconName, size: CGFloat) {
        self.init { Text(title) } icon: { DrawnIcon(icon, size: size) }
    }
}

extension Image {
    /// For iOS's own menus, which show a picture and no other view.
    init(menu name: IconName) {
        let side = UIFontMetrics.default.scaledValue(for: 22)
        let drawing = UIGraphicsImageRenderer(size: CGSize(width: side, height: side)).image { canvas in
            let path = IconShape(name: name).path(in: CGRect(x: 0, y: 0, width: side, height: side))
            let context = canvas.cgContext
            context.addPath(path.strokedPath(IconShape.line(side)).cgPath)
            context.fillPath()
            if name.isFilled {
                context.addPath(path.cgPath)
                context.fillPath()
            }
        }
        self.init(uiImage: drawing.withRenderingMode(.alwaysTemplate))
    }
}

extension Button where Label == SwiftUI.Label<Text, Image> {
    /// A line of one of iOS's own menus.
    init(_ title: String, menu icon: IconName, action: @escaping @MainActor () -> Void) {
        self.init(action: action) { SwiftUI.Label { Text(title) } icon: { Image(menu: icon) } }
    }
}
