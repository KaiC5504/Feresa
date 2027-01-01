import SwiftUI

extension EnvironmentValues {
    /// From Extra high up the panel is under a night sky.
    @Entry var isNight = false
}

/// Where the effort's bar and the middle of its knob are in the panel.
nonisolated struct NightSpot: Equatable {
    var bar: CGRect
    var knob: CGFloat

    static let space = "night"
}

/// The night over the model panel from Extra high up: the knob is Feresa's moon with its star flying round it, over dust
/// in the bar that flashes now and then. The dust keeps its places and sizes, and the moon only slides over it: dust tied
/// to the moon would shrink on the way back from Max.
struct EffortNight: ViewModifier {
    enum Power: Int {
        case none, night, storm

        init(effort: String?) {
            self = switch effort {
            case "xhigh": .night
            case "max": .storm
            default: .none
            }
        }
    }

    let power: Power
    /// Nil until it is laid out.
    let spot: NightSpot?
    @State private var began: Date?
    @State private var night = Going(to: 0)
    @State private var storm = Going(to: 0)
    /// How far the dust shows, which follows the moon more slowly.
    @State private var edge: Going?
    @Environment(\.accessibilityReduceMotion) private var still

    func body(content: Content) -> some View {
        content
            .environment(\.isNight, power != .none)
            .background { sky(isFront: false) }
            .overlay { sky(isFront: true).allowsHitTesting(false) }
            .coordinateSpace(.named(NightSpot.space))
            .onChange(of: spot, initial: true) { _, spot in
                guard let spot else { return }
                edge = edge?.turned(to: spot.knob, over: 1.3) ?? Going(to: spot.knob)
            }
            .task(id: power) {
                let isOn = power != .none
                if isOn, began == nil { began = .now }
                night = night.turned(to: isOn ? 1 : 0, over: isOn ? 0.9 : 0.35)
                storm = storm.turned(to: power == .storm ? 1 : 0, over: 1.4)
                guard !isOn, began != nil else { return }
                try? await Task.sleep(for: .seconds(0.4))
                if !Task.isCancelled { (began, storm) = (nil, Going(to: 0)) }
            }
    }

    @ViewBuilder private func sky(isFront: Bool) -> some View {
        if let began, let spot, let edge {
            NightSky(
                isFront: isFront, began: began, still: still, bar: spot.bar, night: night, storm: storm, edge: edge, knob: spot.knob)
                .animation(still ? nil : .glide, value: spot)
                .accessibilityHidden(true)
        }
    }
}

/// A number on its way to another.
private nonisolated struct Going {
    private var from: Double
    private var to: Double
    private var began = Date.distantPast
    private var lasts = 1.0

    init(to: Double) { (from, self.to) = (to, to) }

    func turned(to: Double, over lasts: Double) -> Going {
        let now = Date.now
        var next = Going(to: to)
        (next.from, next.began, next.lasts) = (at(now), now, lasts)
        return next
    }

    func at(_ now: Date) -> Double {
        let part = max(0, min(1, now.timeIntervalSince(began) / lasts))
        return from + (to - from) * (part < 0.5 ? 4 * pow(part, 3) : 1 - pow(2 - 2 * part, 3) / 2)
    }
}

private struct NightSky: View, Animatable {
    let isFront: Bool
    let began: Date
    let still: Bool
    let bar: CGRect
    let night: Going
    let storm: Going
    let edge: Going
    var knob: CGFloat

    /// By then all the dust is there.
    private static let settled = 4.0

    var animatableData: CGFloat {
        get { knob }
        set { knob = newValue }
    }

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 60, paused: still)) { now in
            let at = still ? Date.distantFuture : now.date
            let scene = NightScene(
                bar: bar, knob: knob, edge: edge.at(at), t: still ? Self.settled : max(0, now.date.timeIntervalSince(began)),
                night: night.at(at), storm: storm.at(at))
            Canvas { pen, size in
                if isFront { scene.paintDust(pen, size) } else { scene.paintSky(pen, size) }
            }
        }
    }
}

private nonisolated struct NightScene {
    let bar: CGRect
    let knob: CGFloat
    let edge: CGFloat
    let t: Double
    let night: Double
    let storm: Double

    private static let radius: CGFloat = 22
    private static let star = Path { path in
        path.move(to: CGPoint(x: 0, y: -1))
        for (to, by) in [
            (CGPoint(x: 1, y: 0), CGPoint(x: 0.1, y: -0.1)), (CGPoint(x: 0, y: 1), CGPoint(x: 0.1, y: 0.1)),
            (CGPoint(x: -1, y: 0), CGPoint(x: -0.1, y: 0.1)), (CGPoint(x: 0, y: -1), CGPoint(x: -0.1, y: -0.1)),
        ] { path.addQuadCurve(to: to, control: by) }
    }
    /// A light that ends without an edge.
    private static let falloff = (0...8).map { (at: Double($0) / 8, light: pow(max(0, cos(Double($0) / 8 * .pi / 2)), 2.6)) }

    private nonisolated struct Star {
        let x, y, r, light, phase: CGFloat
    }

    private nonisolated struct Grain {
        /// `x` along the whole bar, `y` from -1 to 1 across it.
        let x, y, r, phase, pace, drift, light, far, sway, chance: CGFloat
    }

    private static let stars: [Star] = {
        var dice = Dice(seed: 23)
        return (0..<70).map { _ in
            Star(x: dice.roll(), y: dice.roll(), r: 0.4 + dice.roll() * 0.8, light: 0.2 + dice.roll() * 0.6, phase: dice.roll() * 9)
        }
    }()

    private static let grains: [Grain] = {
        var dice = Dice(seed: 91)
        return (0..<354).map { _ in
            let y = (dice.roll() + dice.roll() + dice.roll()) / 3 * 2 - 1
            return Grain(
                x: dice.roll(), y: y, r: 0.35 + pow(dice.roll(), 3) * 0.95, phase: dice.roll() * 2 * .pi, pace: 0.9 + dice.roll() * 1.8,
                drift: 0.006 + dice.roll() * 0.014, light: 0.35 + dice.roll() * 0.65, far: 60 + dice.roll() * 200,
                sway: (dice.roll() - 0.5) * 50, chance: dice.roll())
        }
    }()
    private static let inBar = 264

    /// Dots about as bright are filled in one go: hundreds of fills would not fit in a frame.
    private nonisolated struct Shades {
        private var paths = [Path](repeating: Path(), count: 25)

        mutating func add(_ x: CGFloat, _ y: CGFloat, _ r: CGFloat, _ light: CGFloat) {
            let shade = Int((NightScene.clamp(light) * 24).rounded())
            if shade > 0 { paths[shade].addEllipse(in: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r)) }
        }

        func fill(_ pen: GraphicsContext, _ color: Color) {
            for (at, path) in paths.enumerated() where !path.isEmpty { pen.fill(path, with: .color(color.opacity(Double(at) / 24))) }
        }
    }

    private static func clamp(_ n: CGFloat) -> CGFloat { max(0, min(1, n)) }
    private static func smooth(_ n: CGFloat) -> CGFloat { pow(clamp(n), 2) * (3 - 2 * clamp(n)) }
    private static func part(_ n: Double) -> Double { n - n.rounded(.down) }

    private var lit: CGFloat { Self.smooth((t - 0.5) / 1.2) }
    private var breath: CGFloat { 0.5 + 0.5 * sin(t * 1.15) }

    /// The one at `at` of those that are `few` by night and `many` in a storm, which come and go one after another.
    private func shows(_ at: Int, few: CGFloat, many: CGFloat) -> CGFloat {
        Self.clamp((few + (many - few) * storm - CGFloat(at)) / 14)
    }

    private func glow(_ pen: GraphicsContext, _ radius: CGFloat, _ light: CGFloat) {
        let stops = Self.falloff.map { Gradient.Stop(color: .frost.opacity($0.light * Self.clamp(light)), location: $0.at) }
        let middle = CGPoint(x: knob, y: bar.midY)
        pen.fill(
            Path(ellipseIn: CGRect(x: middle.x - radius, y: middle.y - radius, width: 2 * radius, height: 2 * radius)),
            with: .radialGradient(Gradient(stops: stops), center: middle, startRadius: 0, endRadius: radius))
    }

    func paintSky(_ pen: GraphicsContext, _ size: CGSize) {
        pen.fill(Path(CGRect(origin: .zero, size: size)), with: .color(Color(hex: 0x1b1c20).opacity(night)))
        var shades = Shades()
        for (at, star) in Self.stars.enumerated() {
            let light = star.light * night * shows(at, few: 38, many: 84) * (0.6 + 0.4 * sin(t * 1.1 + star.phase))
            shades.add(star.x * size.width, star.y * size.height, star.r, light)
        }
        shades.fill(pen, .white)
        glow(pen, 150, night * lit * (0.19 + 0.09 * storm + 0.04 * breath))
    }

    func paintDust(_ pen: GraphicsContext, _ size: CGSize) {
        let middle = CGPoint(x: knob, y: bar.midY)
        pen.drawLayer { layer in
            let moon = CGRect(x: middle.x - Self.radius, y: middle.y - Self.radius, width: 2 * Self.radius, height: 2 * Self.radius)
            layer.clip(to: Path(ellipseIn: moon), options: .inverse)
            layer.blendMode = .plusLighter
            paintBar(layer)
            paintSpray(layer, size)
            glow(layer, 40, night * lit * (0.3 + 0.12 * storm + 0.06 * breath))
        }
        paintFlights(pen, middle)
    }

    private func paintBar(_ pen: GraphicsContext) {
        var white = Shades(), frost = Shades()
        for (at, grain) in Self.grains.prefix(Self.inBar).enumerated() {
            let along = Self.part(grain.x + t * grain.drift)
            let x = bar.minX + 1 + along * (bar.width - 2)
            let there = shows(at, few: 150, many: 250) * Self.smooth((edge + 6 - x) / 46) * min(1, along * 14, (1 - along) * 14)
            let landed = Self.smooth((t - 0.1 - grain.chance * 0.9) / 1.1)
            let light = there * landed * night * grain.light
            if light < 0.01 { continue }
            let off = 1 - landed, twinkle = pow(0.5 + 0.5 * sin(t * grain.pace + grain.phase), 2)
            let y = bar.midY + grain.y * 15 + sin(t * 0.5 + grain.phase) * 1.2
            let shine = light * (0.35 + 0.65 * twinkle)
            let place = CGPoint(x: x + grain.far * off * off, y: y + grain.sway * off * landed * 2)
            if grain.chance > 0.6 { frost.add(place.x, place.y, grain.r * 1.1, shine) } else { white.add(place.x, place.y, grain.r * 1.1, shine) }
            let flash = Self.part(t * (0.16 + 0.1 * grain.chance) + grain.phase) / 0.22
            if at % 9 == 0, flash < 1 {
                let swell = sin(flash * .pi)
                fillStar(pen, CGPoint(x: x, y: y), 6 * (0.55 + 0.45 * swell), .white.opacity(swell * there * landed * night))
            }
        }
        white.fill(pen, .white)
        frost.fill(pen, .frost)
    }

    /// The few grains that leave the moon.
    private func paintSpray(_ pen: GraphicsContext, _ size: CGSize) {
        guard t > 1 else { return }
        var white = Shades()
        for (at, grain) in Self.grains.suffix(from: Self.inBar).enumerated() {
            let way = Self.part(t * (0.16 + grain.drift * 6) + grain.chance)
            let x = knob + 16 + way * 22 + sin(grain.phase + way * 3) * 11 * way
            let y = bar.midY + grain.y * 14 - way * way * 70 * (0.3 + grain.light * 0.7)
            let light = sin(way * .pi) * 0.75 * grain.light * night * Self.clamp(t - 1) * shows(at, few: 16, many: 76)
            if x < size.width - 4 { white.add(x, y, grain.r * (1 - way * 0.4), light) }
        }
        white.fill(pen, .white)
    }

    private func paintFlights(_ pen: GraphicsContext, _ middle: CGPoint) {
        let turn = 3 * (1 - Self.smooth(t / 1.6))
        for one in 0..<3 {
            let n = CGFloat(one)
            let light = night * (one == 0 ? 1 : Self.smooth((storm - 0.25 * (n - 1)) / 0.6))
            if light < 0.01 { continue }
            let at = t * (1.25 + 0.2 * n) + n * 2.1 + turn, tilt = -0.42 + n * 0.5
            var tail = Shades()
            for step in (0...20).reversed() {
                let angle = at - CGFloat(step) * 0.045
                let x = cos(angle) * (35 + n * 5), y = sin(angle) * (10 + n * 3)
                let place = CGPoint(x: middle.x + x * cos(tilt) - y * sin(tilt), y: middle.y + x * sin(tilt) + y * cos(tilt))
                // The far half of its way is behind the moon.
                let seen = sin(angle) > 0 ? 1 : Self.clamp((hypot(place.x - middle.x, place.y - middle.y) - 21) / 4)
                if step > 0 {
                    tail.add(place.x, place.y, 1.3 * (1 - CGFloat(step) / 22), 0.5 * (1 - CGFloat(step) / 21) * light * seen)
                } else {
                    tail.fill(pen, .frost)
                    fillStar(pen, place, 6, .frost.opacity(light * seen))
                }
            }
        }
    }

    private func fillStar(_ pen: GraphicsContext, _ at: CGPoint, _ r: CGFloat, _ color: Color) {
        pen.fill(Self.star.applying(CGAffineTransform(translationX: at.x, y: at.y).scaledBy(x: r, y: r)), with: .color(color))
    }
}
