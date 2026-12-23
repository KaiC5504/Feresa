import SwiftUI

/// Feresa's colours, as in the window's `tokens.css`.
nonisolated extension Color {
    init(hex: UInt32) {
        self.init(
            .sRGB, red: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255)
    }

    static let page = Color(hex: 0x191919)
    static let surface = Color(hex: 0x1f1f1f)
    static let raised = Color(hex: 0x2a2a2a)
    static let composer = Color(hex: 0x262626)
    static let well = Color(hex: 0x151515)
    static let button = Color(hex: 0x333333)
    static let text1 = Color(hex: 0xeeeeee)
    static let text2 = Color(hex: 0xb4b4b4)
    static let text3 = Color(hex: 0x8e8e8e)
    static let hair = Color.white.opacity(0.07)
    static let hair2 = Color.white.opacity(0.12)
    static let frost = Color(hex: 0xc2e4ff)
    static let moon = Color(hex: 0xffca16)
    static let failed = Color(hex: 0xff9592)
    static let added = Color(hex: 0x3dd68c)
    static let merged = Color(hex: 0xb9a7ff)
}

/// The night-sky marks from the PC's sidebar, on its 16 point grid.
struct StatusMark: View {
    enum Kind { case needsYou, running, finished, failed, idle }

    let kind: Kind
    var size: CGFloat = 20
    /// Off where nothing may keep moving, as on the Live card.
    var twinkles = true

    var body: some View {
        mark
            .foregroundStyle(color)
            .frame(width: size, height: size)
            .accessibilityElement()
            .accessibilityLabel(label)
    }

    @ViewBuilder private var mark: some View {
        switch kind {
        case .running:
            ZStack {
                Star(centre: CGPoint(x: 6.6, y: 9.2), reach: 6.4).modifier(Twinkle(on: twinkles, late: false))
                Star(centre: CGPoint(x: 13.2, y: 3.4), reach: 3).modifier(Twinkle(on: twinkles, late: true))
            }
        case .needsYou: Moon()
        case .finished:
            ZStack {
                Circle().frame(width: size * 8.2 / 16, height: size * 8.2 / 16)
                Ellipse().stroke(lineWidth: size * 1.3 / 16)
                    .frame(width: size * 15.6 / 16, height: size * 5 / 16)
                    .rotationEffect(.degrees(-24))
            }
        case .failed:
            ZStack {
                Star(centre: CGPoint(x: 5.4, y: 10.6), reach: 4.8)
                Trail().stroke(style: StrokeStyle(lineWidth: size * 1.3 / 16, lineCap: .round))
            }
        case .idle: Circle().frame(width: size * 4.4 / 16, height: size * 4.4 / 16)
        }
    }

    private var color: Color {
        switch kind {
        case .needsYou: .moon
        case .running: .frost
        case .finished: .text1
        case .failed: .failed
        case .idle: .text3
        }
    }

    private var label: String {
        switch kind {
        case .needsYou: "Needs you"
        case .running: "Working"
        case .finished: "Finished"
        case .failed: "Failed"
        case .idle: "Idle"
        }
    }
}

private struct Twinkle: ViewModifier {
    let on: Bool
    let late: Bool
    @Environment(\.accessibilityReduceMotion) private var still

    func body(content: Content) -> some View {
        if on, !still {
            content.phaseAnimator([late, !late]) { star, dim in
                star.opacity(dim ? 0.55 : 1).scaleEffect(dim ? 0.8 : 1)
            } animation: { _ in .easeInOut(duration: 1.3) }
        } else {
            content
        }
    }
}

/// A four-pointed star with hollow sides.
private nonisolated struct Star: Shape {
    let centre: CGPoint
    let reach: CGFloat

    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 16
        func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: (centre.x + x * reach) * unit, y: (centre.y + y * reach) * unit)
        }
        // How far along each side its two curves bend in.
        let near: CGFloat = 0.134, far: CGFloat = 0.353
        var path = Path()
        path.move(to: at(0, -1))
        for (x, y) in [(1.0, -1.0), (1, 1), (-1, 1), (-1, -1)] as [(CGFloat, CGFloat)] {
            let tall = x * y < 0
            path.addCurve(
                to: tall ? at(x, 0) : at(0, y),
                control1: tall ? at(x * near, y * far) : at(x * far, y * near),
                control2: tall ? at(x * far, y * near) : at(x * near, y * far))
        }
        path.closeSubpath()
        return path
    }
}

private nonisolated struct Moon: Shape {
    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 16
        func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x * unit, y: y * unit) }
        let full = Path(ellipseIn: CGRect(x: 1.65 * unit, y: 1.41 * unit, width: 13.2 * unit, height: 13.2 * unit))
        let shade = Path(ellipseIn: CGRect(x: 8.8 * unit, y: -0.8 * unit, width: 11.2 * unit, height: 11.2 * unit))
        return full.subtracting(shade)
    }
}

private nonisolated struct Trail: Shape {
    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 16
        var path = Path()
        for (from, to) in [((9.6, 6.4), (14.0, 2.0)), ((7.4, 4.8), (9.6, 2.6)), ((11.2, 8.6), (13.4, 6.4))] {
            path.move(to: CGPoint(x: from.0 * unit, y: from.1 * unit))
            path.addLine(to: CGPoint(x: to.0 * unit, y: to.1 * unit))
        }
        return path
    }
}

/// Feresa's fin over its line, on the icon's 480 point grid.
nonisolated struct Fin: Shape {
    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 480
        func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x * unit, y: y * unit) }
        var path = Path()
        path.move(to: at(388.42, 300))
        path.addCurve(to: at(121, 77), control1: at(342.35, 202.48), control2: at(269.89, 91.49))
        path.addCurve(to: at(113.07, 300), control1: at(164.18, 107.14), control2: at(182.8, 201.66))
        path.closeSubpath()
        path.addLines([at(30, 390), at(90, 360), at(390, 360), at(450, 390), at(390, 420), at(90, 420)])
        path.closeSubpath()
        return path
    }
}
