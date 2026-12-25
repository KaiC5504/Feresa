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

/// Feresa's logo, the large drawing of apps/desktop/src/shell/logo.ts.
nonisolated struct Logo: Shape {
    private static let outline =
        "M23.28 23.02 C24.2 24.62 25.44 25.95 26.9 26.96 C25.14 27.96 23.32 28.84 21.46 29.61 C19.15 30.56 16.76 31.35 14.32 31.89 C13.66 32.04 13 32.16 12.33 32.27 C11.82 32.35 11.31 32.41 10.79 32.46 C10.41 32.49 10.03 32.52 9.65 32.53 C9.63 32.53 9.61 32.53 9.59 32.53 C7.19 29.17 6.23 24.83 7.27 20.53 C9.11 12.94 16.57 8.11 24.25 9.53 C21.22 13.41 20.83 18.74 23.28 23.02 Z M35.41 28.99 C32.76 36.34 24.82 40.34 17.33 38.09 C16.41 37.81 15.53 37.45 14.7 37.01 C16.64 36.6 18.56 36.05 20.44 35.42 C24.57 34.04 28.57 32.24 32.34 30.06 C32.87 29.75 33.4 29.43 33.93 29.1 C34.42 29.1 34.91 29.06 35.41 28.99 Z M4.8 26.95 C4.64 27.17 4.48 27.39 4.33 27.61 C4.2 27.81 4.06 28.03 3.94 28.24 C3.34 29.3 2.86 30.63 3.33 31.83 C3.38 31.97 3.45 32.11 3.53 32.24 C3.64 32.42 3.78 32.59 3.93 32.74 C4.17 32.99 4.46 33.19 4.76 33.36 C5.24 33.62 5.77 33.8 6.3 33.92 C7.13 34.12 7.99 34.19 8.84 34.2 C10.21 34.22 11.58 34.08 12.93 33.85 C15.55 33.42 18.11 32.67 20.59 31.73 C23.55 30.62 26.42 29.24 29.1 27.58 C30.48 26.72 31.82 25.79 33.07 24.74 C33.81 24.13 34.51 23.48 35.15 22.77 C33.98 21.94 32.55 21.37 30.86 21.05 C35.38 20.19 38.07 17.5 38.93 12.98 C39.79 17.5 42.48 20.19 47 21.05 C42.48 21.91 39.79 24.6 38.93 29.11 C38.61 27.42 38.03 25.99 37.2 24.81 C37.16 24.85 37.11 24.88 37.07 24.91 C35.44 26.18 33.71 27.32 31.94 28.37 C28.86 30.18 25.61 31.73 22.27 33 C19.31 34.13 16.26 35.05 13.15 35.62 C12.33 35.77 11.51 35.89 10.69 35.99 C10.06 36.06 9.43 36.11 8.8 36.13 C8.34 36.15 7.88 36.16 7.41 36.15 C6.99 36.14 6.56 36.11 6.14 36.07 C5.85 36.04 5.55 36 5.26 35.95 C4.99 35.9 4.73 35.85 4.46 35.78 C3.27 35.48 2 34.91 1.37 33.79 C1.29 33.63 1.22 33.47 1.16 33.3 C1.06 33.02 1.01 32.72 1 32.42 C0.99 31.95 1.06 31.48 1.2 31.04 C1.38 30.42 1.67 29.83 2 29.28 C2.51 28.42 3.14 27.64 3.82 26.91 C4.28 26.41 4.76 25.94 5.26 25.49 C5.28 25.75 5.31 26.02 5.35 26.28 C5.16 26.5 4.98 26.72 4.8 26.95 Z"

    private static let drawing: Path = {
        var path = Path()
        var command: Character = "M"
        var numbers: [CGFloat] = []
        func at(_ index: Int) -> CGPoint { CGPoint(x: numbers[index], y: numbers[index + 1]) }
        for word in outline.split(separator: " ") {
            if word == "Z" {
                path.closeSubpath()
                continue
            }
            if let first = word.first, first.isLetter { command = first }
            numbers.append(CGFloat(Double(word.drop(while: \.isLetter)) ?? 0))
            guard numbers.count == (command == "C" ? 6 : 2) else { continue }
            switch command {
            case "M": path.move(to: at(0))
            case "C": path.addCurve(to: at(4), control1: at(0), control2: at(2))
            default: path.addLine(to: at(0))
            }
            numbers = []
        }
        return path
    }()

    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 48
        return Self.drawing.applying(CGAffineTransform(scaleX: unit, y: unit))
    }
}
