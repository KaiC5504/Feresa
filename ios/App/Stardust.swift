import SwiftUI

/// The dust of the New pill: grains that fly in and pack into it, drift off its edge, and blow away.
/// The window's `apps/desktop/src/chat/stardust.ts`, drawn on the same 340 by 54 points.
private nonisolated struct Dust {
    static let shared = Dust()
    static let size = CGSize(width: 340, height: 54)
    static let going = 1.3
    static let coming = 1.9
    static let top: CGFloat = 14
    private static let middle: CGFloat = 27
    /// Where the pill ends.
    private static let end: CGFloat = 60

    private struct Grain {
        var x: CGFloat, y: CGFloat, phase: Double, far: CGFloat, sway: CGFloat, r: CGFloat
        var period = 1.0
    }

    private var body: [Grain] = []
    private var edge: [Grain] = []
    private var holes = Path()
    private var rough: [CGFloat] = []

    private init() {
        // Drawn from a fixed seed, so every pill is the same one.
        var seed = 77
        func random() -> CGFloat {
            seed = seed * 16_807 % 2_147_483_647
            return CGFloat(seed) / 2_147_483_647
        }
        func grain(from: CGFloat) -> Grain {
            while true {
                let x = from + random() * (Self.end - from), y = 2 + random() * 22
                let inside = hypot(x - max(13, min(Self.end - 11, x)), y - 13) <= 11
                if x > 2, inside { return Grain(x: x, y: y + Self.top, phase: random(), far: 0, sway: 0, r: 0) }
            }
        }
        for _ in 0..<420 {
            var one = grain(from: 2)
            (one.far, one.sway, one.r) = (60 + random() * 230, (random() - 0.5) * 38, 0.5 + random() * 0.95)
            body.append(one)
        }
        for _ in 0..<240 {
            var one = grain(from: 43)
            (one.far, one.sway, one.r) = (40 + pow(random(), 1.6) * 230, (random() - 0.5) * 52, 0.45 + random() * 1.05)
            one.period = 3.2 + random() * 4
            edge.append(one)
        }
        for _ in 0..<44 {
            let t = pow(random(), 0.7)
            let y = Self.top + 1 + random() * 24, r = 0.8 + t * 2.3
            holes.addEllipse(in: CGRect(x: 45 + t * 17 - r, y: y - r, width: 2 * r, height: 2 * r))
        }
        rough = (0..<23).map { _ in (random() - 0.5) * 13 }
    }

    private static func clamp(_ n: CGFloat) -> CGFloat { max(0, min(1, n)) }
    private static func smooth(_ n: CGFloat) -> CGFloat { pow(clamp(n), 2) * (3 - 2 * clamp(n)) }

    /// Draws the pill `t` seconds after it began to arrive; `gone` counts from 0 to 1 as it blows away.
    func paint(_ pen: GraphicsContext, t: Double, gone: Double) {
        let along = t / Self.coming
        let whole = gone > 0 ? 1 - gone : Self.smooth(along) * 0.35 + Self.clamp(along) * 0.65
        /// How far from the left it is packed.
        let front = Self.end * (whole * 1.6 - 1) / 0.6
        // Grains about as bright are filled in one go: hundreds of fills would not fit in a frame.
        var shades = [Path](repeating: Path(), count: 17)
        func grain(_ x: CGFloat, _ y: CGFloat, _ r: CGFloat, _ alpha: CGFloat) {
            let shade = Int((Self.clamp(alpha) * 16).rounded())
            shades[shade].addEllipse(in: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r))
        }
        if front > -7 {
            pen.drawLayer { layer in
                if whole < 1 { layer.clip(to: packed(front)) }
                let pill = CGRect(x: 2, y: Self.top + 2, width: Self.end - 2, height: 22)
                layer.fill(Path(roundedRect: pill, cornerRadius: 11), with: .color(.white))
                layer.blendMode = .destinationOut
                layer.fill(holes, with: .color(.white))
            }
        }
        if whole < 1 {
            for one in body {
                let landed = Self.clamp(whole * 1.6 - one.x / Self.end * 0.6)
                if landed <= 0 || (landed >= 1 && one.x < front - 14) { continue }
                let k = pow(1 - landed, 2.4)
                let sway = sin(one.phase * 6.3 + k * 6) * one.sway * k * (1 - k) * 2.6
                grain(
                    one.x + one.far * k, Self.middle + (one.y - Self.middle) * (1 - k * 0.7) + sway,
                    one.r * (1 - k * 0.45), landed * 5)
            }
        }
        for one in edge {
            let cycle = (t / one.period + one.phase).truncatingRemainder(dividingBy: 1)
            let f = max(0, (cycle - 0.4) / 0.6)
            let there = f > 0 ? Self.smooth((whole - 0.5) / 0.35) : Self.clamp((front - one.x + 8) / 8)
            if there == 0 { continue }
            let sway = sin(one.phase * 20 + f * 6.5) * one.sway * f * (1 - f) * 2
            grain(
                one.x + one.far * pow(f, 1.5), Self.middle + (one.y - Self.middle) * (1 - f * 0.75) + sway,
                one.r * (1 - f * 0.5), there * min(cycle / 0.07, 1) * pow(1 - f, 0.75))
        }
        for (at, shade) in shades.enumerated() where at > 0 && !shade.isEmpty {
            pen.fill(shade, with: .color(.white.opacity(Double(at) / 16)))
        }
        pen.drawLayer { layer in
            if whole < 1 { layer.clip(to: Path(CGRect(x: 0, y: 0, width: max(0, front), height: Self.size.height))) }
            let word = Text(verbatim: "New").font(.system(size: 12.5, weight: .semibold)).foregroundStyle(Color(hex: 0x151515))
            layer.draw(word, at: CGPoint(x: 29, y: Self.middle))
        }
    }

    private func packed(_ front: CGFloat) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: 0, y: Self.top + 1))
        for (at, n) in rough.enumerated() {
            path.addLine(to: CGPoint(x: max(0, front - 5 + n), y: Self.top + 1 + CGFloat(at) * 1.1))
        }
        path.addLine(to: CGPoint(x: 0, y: Self.top + 26))
        path.closeSubpath()
        return path
    }
}

/// Says that an answer is new. It is made of dust when it first shows, and blows away once `going`.
struct NewPill: View {
    /// The answer's id: one that was there before does not arrive again.
    let id: String
    let going: Bool
    let gone: () -> Void
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var began = Date.distantPast
    @State private var left: Date?
    /// Dust that only drifts is slow, so fewer pictures of it look as smooth.
    @State private var drifts = false
    @State private var inView = true

    private static var arrived: Set<String> = []
    /// How long a pill that does not arrive has been there.
    private static let settled = 20.0

    var body: some View {
        TimelineView(.animation(minimumInterval: drifts ? 1 / 30 : nil, paused: still || !inView)) { now in
            Canvas(rendersAsynchronously: true) { pen, _ in
                let t = still || began == .distantPast ? Self.settled : now.date.timeIntervalSince(began)
                let gone = left.map { min(1, max(0.001, now.date.timeIntervalSince($0) / Dust.going)) } ?? 0
                Dust.shared.paint(pen, t: t, gone: gone)
            }
        }
        .frame(width: Dust.size.width, height: Dust.size.height)
        .offset(y: -Dust.top)
        .frame(width: 62, height: 26, alignment: .topLeading)
        .allowsHitTesting(false)
        .accessibilityElement()
        .accessibilityLabel("New")
        .onScrollVisibilityChange(threshold: 0.01) { inView = $0 }
        .onAppear {
            guard began == .distantPast else { return }
            let arrives = Self.arrived.insert(id).inserted
            began = Date(timeIntervalSinceNow: arrives ? 0 : -Self.settled)
        }
        .task(id: going) {
            if going {
                if still { return gone() }
                drifts = false
                left = .now
                try? await Task.sleep(for: .seconds(Dust.going))
                if !Task.isCancelled { gone() }
            } else {
                left = nil
                try? await Task.sleep(for: .seconds(Dust.coming))
                if !Task.isCancelled { drifts = true }
            }
        }
    }
}
