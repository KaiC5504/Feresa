import SwiftUI

/// Gives the same stars every time.
struct Dice {
    var seed: Int
    mutating func roll() -> CGFloat {
        seed = seed * 16807 % 2_147_483_647
        return CGFloat(seed) / 2_147_483_647
    }
}

/// The PC's sidebar sky, across the top of a page.
struct Sky: View {
    private static let nodes: [CGPoint] = [
        (35, 64), (91, 40), (151, 74), (201, 54), (267, 92), (336, 58), (396, 84), (365, 138), (283, 152),
    ].map { CGPoint(x: $0.0, y: $0.1) }
    private static let links = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 7), (7, 8), (8, 4)]

    var body: some View {
        Canvas { canvas, size in
            canvas.scaleBy(x: size.width / 440, y: 1)
            var dice = Dice(seed: 23)
            for _ in 0..<60 {
                let x = dice.roll() * 440, y = dice.roll() * 180
                let r = 0.4 + dice.roll() * 0.6
                dot(canvas, CGPoint(x: x, y: y), r, 0.15 + dice.roll() * 0.5)
            }
            for (a, b) in Self.links {
                var line = Path()
                line.move(to: Self.nodes[a])
                line.addLine(to: Self.nodes[b])
                canvas.stroke(line, with: .color(.white.opacity(0.2)), lineWidth: 1)
            }
            for node in Self.nodes { dot(canvas, node, 1.7, 0.6) }
        }
        .frame(height: 190)
        .mask(LinearGradient(stops: [.init(color: .black, location: 0.4), .init(color: .clear, location: 1)],
                             startPoint: .top, endPoint: .bottom))
        .opacity(0.75)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private func dot(_ canvas: GraphicsContext, _ at: CGPoint, _ r: CGFloat, _ opacity: CGFloat) {
        canvas.fill(
            Path(ellipseIn: CGRect(x: at.x - r, y: at.y - r, width: 2 * r, height: 2 * r)),
            with: .color(.white.opacity(opacity)))
    }
}

/// The few stars in the main button.
struct ButtonStars: View {
    var body: some View {
        Canvas { canvas, size in
            var dice = Dice(seed: 71)
            var tile: CGFloat = 0
            while tile < size.width {
                for i in 0..<14 {
                    let x = tile + CGFloat(i) * 14 + dice.roll() * 12
                    let y = (i % 2 == 0 ? 38 : 4) + dice.roll() * 6
                    let r = 0.5 + dice.roll() * 0.4
                    canvas.fill(
                        Path(ellipseIn: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r)),
                        with: .color(.white.opacity(0.4 + dice.roll() * 0.5)))
                }
                tile += 200
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// The phone and the PC, and a line that joins them once they know each other.
struct TwoStars: View {
    let joined: Bool
    let pc: String
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        VStack(spacing: 18) {
            HStack(spacing: 0) {
                star(lit: true)
                Capsule().fill(.white.opacity(0.5)).frame(height: 1.2)
                    .scaleEffect(x: joined ? 1 : 0, anchor: .leading)
                    .animation(still ? nil : .timingCurve(0.22, 1, 0.36, 1, duration: 0.9), value: joined)
                    .padding(.horizontal, -8)
                star(lit: joined)
            }
            .padding(.horizontal, 38)
            HStack {
                Text("iPhone").frame(width: 100)
                Spacer(minLength: 0)
                Text(pc).lineLimit(1).frame(width: 100)
            }
            .font(.system(size: 15, weight: .medium))
            .foregroundStyle(Color.text2)
        }
        .frame(maxWidth: 316)
    }

    private func star(lit: Bool) -> some View {
        ZStack {
            Circle().fill(.white.opacity(0.12)).frame(width: 24, height: 24)
            Circle().fill(.white).frame(width: 8, height: 8)
        }
        .opacity(lit ? 1 : 0.35)
        .animation(.easeOut(duration: 0.4).delay(still ? 0 : 0.6), value: lit)
    }
}
