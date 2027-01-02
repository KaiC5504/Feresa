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
    static let sheet = Color(hex: 0x212121)
    static let composer = Color(hex: 0x262626)
    static let well = Color(hex: 0x151515)
    static let code = Color(hex: 0x101010)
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
    enum Kind {
        case needsYou, running, waiting, finished, failed, idle

        var words: String {
            switch self {
            case .needsYou: "Needs you"
            case .running: "Running"
            case .waiting: "Waiting"
            case .finished: "Finished"
            case .failed: "Failed"
            case .idle: "Idle"
            }
        }
    }

    let kind: Kind
    var size: CGFloat = 20
    /// Off where nothing may keep moving, as on the Live card.
    var twinkles = true

    var body: some View {
        mark
            .foregroundStyle(color)
            .frame(width: size, height: size)
            .accessibilityElement()
            .accessibilityLabel(kind.words)
    }

    @ViewBuilder private var mark: some View {
        switch kind {
        case .running:
            ZStack {
                Star(centre: CGPoint(x: 6.6, y: 9.2), reach: 6.4).modifier(Twinkle(on: twinkles, late: false))
                Star(centre: CGPoint(x: 13.2, y: 3.4), reach: 3).modifier(Twinkle(on: twinkles, late: true))
            }
        // The line adds half its width all round, so at full reach they look larger than the filled stars.
        case .waiting:
            ZStack {
                Star(centre: CGPoint(x: 6.6, y: 9.2), reach: 5.6)
                    .stroke(style: StrokeStyle(lineWidth: size * 1.2 / 16, lineJoin: .round))
                Star(centre: CGPoint(x: 13.2, y: 3.4), reach: 2.5)
                    .stroke(style: StrokeStyle(lineWidth: size / 16, lineJoin: .round))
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
        case .running, .waiting: .frost
        case .finished: .text1
        case .failed: .failed
        case .idle: .text3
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
nonisolated struct Star: Shape {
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

nonisolated extension Path {
    /// Reads absolute M, L, C and Z alone, each number a word of its own.
    init(outline: String) {
        self.init()
        var command: Character = "M"
        var numbers: [CGFloat] = []
        func at(_ index: Int) -> CGPoint { CGPoint(x: numbers[index], y: numbers[index + 1]) }
        for word in outline.split(separator: " ") {
            if word == "Z" {
                closeSubpath()
                continue
            }
            if let first = word.first, first.isLetter { command = first }
            numbers.append(CGFloat(Double(word.drop(while: \.isLetter)) ?? 0))
            guard numbers.count == (command == "C" ? 6 : 2) else { continue }
            switch command {
            case "M": move(to: at(0))
            case "C": addCurve(to: at(4), control1: at(0), control2: at(2))
            default: addLine(to: at(0))
            }
            numbers = []
        }
    }
}

/// Feresa's logo, the large drawing of apps/desktop/src/shell/logo.ts.
nonisolated struct Logo: Shape {
    private static let outline =
        "M23.2797 23.0188 C24.1965 24.6183 25.4418 25.95 26.8973 26.9557 C26.8915 26.959 26.8857 26.9623 26.8799 26.9656 C25.6496 27.666 24.3377 28.334 22.9876 28.9454 C21.6375 29.5568 20.2492 30.1116 18.8697 30.5898 C17.4902 31.068 16.1196 31.4694 14.8068 31.7797 C13.494 32.0899 12.239 32.3087 11.092 32.4295 C10.5651 32.4849 10.0609 32.5195 9.5847 32.5341 C7.1928 29.1719 6.2282 24.8344 7.2708 20.5334 C9.1121 12.938 16.5708 8.1078 24.2548 9.5348 C21.2155 13.412 20.8299 18.7446 23.2797 23.0188 Z M35.4075 28.9926 C32.755 36.3442 24.8174 40.3388 17.3329 38.0886 C16.403 37.809 15.5205 37.4452 14.6914 37.0078 C16.211 36.6829 17.793 36.2631 19.4042 35.7571 C21.2327 35.1829 23.0985 34.4977 24.9476 33.7205 C26.7968 32.9433 28.629 32.0741 30.3897 31.137 C31.6088 30.4882 32.7934 29.8069 33.9269 29.1021 C34.418 29.096 34.9123 29.0599 35.4075 28.9926 Z M3.7365 28.6256 C3.3479 29.402 3.1488 30.1235 3.1415 30.7693 C3.1343 31.4151 3.3189 31.9851 3.6857 32.4634 C4.0526 32.9418 4.6017 33.3284 5.3124 33.6134 C6.0231 33.8984 6.8954 34.0817 7.899 34.1597 C8.9026 34.2378 10.0374 34.2107 11.2659 34.0814 C12.4943 33.9521 13.8162 33.7206 15.1888 33.3962 C16.5615 33.0718 17.9848 32.6545 19.4137 32.1592 C20.8427 31.6639 22.2772 31.0906 23.6728 30.4585 C25.0685 29.8265 26.4251 29.1359 27.7017 28.4092 C28.9782 27.6824 30.1746 26.9197 31.2555 26.1454 C32.3364 25.371 33.3017 24.585 34.1241 23.8119 C34.4972 23.4612 34.8409 23.1131 35.1535 22.7698 C33.9777 21.9412 32.548 21.3665 30.8642 21.0458 C35.3822 20.1852 38.0715 17.4959 38.9321 12.9779 C39.7927 17.4959 42.482 20.1852 47 21.0458 C42.482 21.9063 39.7927 24.5956 38.9321 29.1137 C38.6104 27.4246 38.0331 25.9911 37.2001 24.8132 C36.3529 25.4732 35.4437 26.1274 34.4842 26.7678 C32.9671 27.7803 31.3245 28.7579 29.6093 29.6707 C27.8942 30.5835 26.1069 31.4315 24.304 32.1892 C22.5012 32.947 20.683 33.6145 18.9065 34.1724 C17.1299 34.7303 15.3952 35.1785 13.7555 35.505 C12.1159 35.8315 10.5715 36.0362 9.169 36.1148 C7.7665 36.1933 6.506 36.1458 5.4243 35.9757 C4.3426 35.8057 3.44 35.5133 2.7414 35.1096 C2.0427 34.706 1.5483 34.1913 1.2698 33.5836 C0.9913 32.9758 0.9288 32.2752 1.0805 31.5053 C1.2322 30.7353 1.5979 29.8962 2.1626 29.0157 C2.7273 28.1351 3.4907 27.2132 4.4259 26.28 C4.694 26.0125 4.9702 25.7436 5.2589 25.4745 C5.283 25.7445 5.3136 26.0125 5.3507 26.2785 C4.6491 27.0965 4.1068 27.8859 3.7365 28.6256 Z"

    private static let drawing = Path(outline: outline)

    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 48
        return Self.drawing.applying(CGAffineTransform(scaleX: unit, y: unit))
    }
}
