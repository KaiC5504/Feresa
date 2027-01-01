import SwiftUI

extension EnvironmentValues {
    /// From High up the panel is under a night sky.
    @Entry var isNight = false
}

/// Where the effort's bar is in the panel, and what there is on it.
nonisolated struct NightSpot: Equatable {
    var bar: CGRect
    /// The middle of the knob, where the finger or the picked level has it; nil without a level.
    var knob: CGFloat?
    /// How strong the night is at each level, from 0 to 1.
    var lights: [CGFloat]

    static let space = "night"
    static let knobSize: CGFloat = 44

    /// From 0 at the middle of the first level to 1 at that of the last.
    func part(of x: CGFloat) -> CGFloat {
        let length = bar.width - Self.knobSize
        return length > 0 ? clamp((x - bar.minX - Self.knobSize / 2) / length) : 0
    }

    fileprivate func light(at x: CGFloat) -> CGFloat {
        guard lights.count > 1 else { return lights.first ?? 0 }
        let along = part(of: x) * CGFloat(lights.count - 1), before = min(Int(along), lights.count - 2)
        return mix(lights[before], lights[before + 1], along - CGFloat(before))
    }
}

/// The night over the model panel from High up: the knob is Feresa's moon with its star flying round it, and a river of
/// dust runs along the bar into it. All of it follows from where the knob is, so that no step between two levels shows.
struct EffortNight: ViewModifier {
    static func light(of effort: String?) -> CGFloat {
        switch effort {
        case "high": 1 / 3
        case "xhigh": 2 / 3
        case "max": 1
        default: 0
        }
    }

    let isOn: Bool
    let sky: NightSky
    let spot: NightSpot?
    /// Whether anything still moves.
    let runs: Bool

    func body(content: Content) -> some View {
        content
            .environment(\.isNight, isOn)
            .animation(.easeInOut(duration: 0.7), value: isOn)
            .background { NightFrames(sky: sky, spot: spot, runs: runs) { $0.paintSky($1, $2) } }
            .overlay { NightFrames(sky: sky, spot: spot, runs: runs) { scene, pen, _ in scene.paintRiver(pen) }.allowsHitTesting(false) }
            .coordinateSpace(.named(NightSpot.space))
    }
}

private struct NightFrames: View {
    let sky: NightSky
    let spot: NightSpot?
    let runs: Bool
    let paint: @Sendable (NightScene, GraphicsContext, CGSize) -> Void

    init(sky: NightSky, spot: NightSpot?, runs: Bool, paint: @escaping @Sendable (NightScene, GraphicsContext, CGSize) -> Void) {
        (self.sky, self.spot, self.runs, self.paint) = (sky, spot, runs, paint)
    }

    var body: some View {
        if let spot {
            TimelineView(.animation(paused: !runs)) { now in
                let scene = sky.scene(at: now.date, spot)
                Canvas { pen, size in
                    if scene.night > 0.004 { paint(scene, pen, size) }
                }
            }
            .accessibilityHidden(true)
        }
    }
}

/// Moves the knob and all that follows it. Whoever draws first in a frame moves it on; the others get the same.
final class NightSky {
    /// A spring without a bounce, which keeps its speed when its goal changes on the way.
    private struct Follow {
        var at: CGFloat = 0
        var speed: CGFloat = 0

        mutating func go(to goal: CGFloat, pull: CGFloat, _ time: CGFloat) {
            speed += (pull * pull * (goal - at) - 2 * pull * speed) * time
            at += speed * time
        }
    }

    /// Set with Reduce Motion: all is at its end at once, and stands.
    var stands = false
    private var last: Date?
    private var settled: NightSpot?
    private var knob = Follow()
    private var night = Follow()
    private var effort = Follow()
    private var clock: CGFloat = 0
    private var flow: CGFloat = 0
    private var spin: CGFloat = 0
    private var grains = NightGrain.all

    fileprivate func scene(at date: Date, _ spot: NightSpot) -> NightScene {
        if stands {
            stand(spot)
        } else {
            go(to: date, spot)
        }
        return NightScene(
            bar: spot.bar, knob: knob.at, night: clamp(night.at), effort: clamp(effort.at), clock: clock, spin: spin, grains: grains)
    }

    /// Where the knob and the night are, for the bar itself.
    func bar(at date: Date, _ spot: NightSpot) -> (knob: CGFloat, night: CGFloat) {
        let scene = scene(at: date, spot)
        return (scene.knob, scene.night)
    }

    private func go(to date: Date, _ spot: NightSpot) {
        guard let last else {
            knob.at = spot.knob ?? spot.bar.minX
            last = date
            return
        }
        // A frame that came late must not throw the dust.
        let time = CGFloat(min(date.timeIntervalSince(last), 1 / 30))
        guard time > 0 else { return }
        self.last = date
        settled = nil
        for _ in 0..<2 { step(time / 2, spot) }
        for at in grains.indices { grains[at].run(time, knob: knob.at, speed: knob.speed, effort: clamp(effort.at), flow: flow, bar: spot.bar) }
    }

    private func step(_ time: CGFloat, _ spot: NightSpot) {
        if let goal = spot.knob { knob.go(to: goal, pull: 11, time) }
        let light = spot.knob == nil ? 0 : spot.light(at: knob.at)
        effort.go(to: light, pull: 6, time)
        night.go(to: smooth((light - 0.05) / 0.25), pull: 5.5, time)
        clock += time
        flow += time * mix(0.5, 2.2, effort.at)
        spin += time * mix(1, 1.9, effort.at)
    }

    private func stand(_ spot: NightSpot) {
        guard settled != spot else { return }
        settled = spot
        let light = spot.knob == nil ? 0 : spot.light(at: spot.knob ?? 0)
        knob = Follow(at: spot.knob ?? spot.bar.minX)
        (effort, night) = (Follow(at: light), Follow(at: smooth((light - 0.05) / 0.25)))
        (clock, flow, spin, grains) = (4, 4, 4, NightGrain.all)
        guard light > 0 else { return }
        for _ in 0..<120 {
            for at in grains.indices { grains[at].run(1 / 30, knob: knob.at, speed: 0, effort: light, flow: flow, bar: spot.bar) }
        }
    }
}

private nonisolated func clamp(_ n: CGFloat) -> CGFloat { max(0, min(1, n)) }
private nonisolated func smooth(_ n: CGFloat) -> CGFloat { clamp(n) * clamp(n) * (3 - 2 * clamp(n)) }
private nonisolated func mix(_ a: CGFloat, _ b: CGFloat, _ part: CGFloat) -> CGFloat { a + (b - a) * part }

/// A grain of the river.
private nonisolated struct NightGrain {
    /// From -1 to 1 across the bar.
    let lane: CGFloat
    let radius, phase, pace, light, chance: CGFloat
    var place: CGPoint?
    var speed = CGVector.zero
    /// It comes up slowly wherever it starts.
    var shown: CGFloat = 0
    /// How much of it the place it is at lets through.
    var seen: CGFloat = 0

    static let all: [NightGrain] = {
        var dice = Dice(seed: 91)
        return (0..<440).map { _ in
            NightGrain(
                lane: (dice.roll() + dice.roll() + dice.roll()) / 3 * 2 - 1, radius: (0.4 + pow(dice.roll(), 3) * 0.95) * 1.1,
                phase: dice.roll() * 2 * .pi, pace: 0.7 + dice.roll() * 1.3, light: 0.4 + dice.roll() * 0.6, chance: dice.roll())
        }
    }()

    mutating func run(_ time: CGFloat, knob: CGFloat, speed moon: CGFloat, effort: CGFloat, flow: CGFloat, bar: CGRect) {
        let start = bar.minX + 1
        guard var at = place, abs(knob - at.x) >= 15 else {
            // Half of it starts on the way: a river from its start alone would take seconds to reach the moon.
            let x = place == nil || Bool.random() ? start + .random(in: 0...1) * max(20, knob - start - 30) : start + .random(in: 0...6)
            place = CGPoint(x: x, y: bar.midY + lane * 15)
            (speed, shown, seen) = (CGVector(dx: 20, dy: 0), 0, 0)
            return
        }
        let ahead = knob - at.x, near = exp(-abs(ahead) / 42)
        let pace = mix(14, 78, effort) * (0.55 + 0.9 * chance)
        // What the moon has left behind on its way back falls into it from the other side.
        let along = (ahead > 0 ? pace * (1 + 1.3 * near) : -(46 - ahead * 2.6)) + moon * near * 0.85
        let across = (bar.midY + lane * 15 * (1 - 0.45 * near) - at.y) * 2.2 + sin(at.x * 0.035 - flow * 1.4 + phase) * 7
        speed.dx += (along - speed.dx) * min(1, time * 4)
        speed.dy += (across - speed.dy) * min(1, time * 5)
        shown += (1 - shown) * min(1, time * 1.3)
        seen = shown * clamp((at.x - start) / 26) * (0.45 + 0.55 * exp(-abs(ahead) / 120)) * clamp((abs(ahead) - 14) / 12)
        at.x += speed.dx * time
        at.y = max(bar.midY - 16.5, min(bar.midY + 16.5, at.y + speed.dy * time))
        place = at
    }
}

private nonisolated struct NightScene {
    let bar: CGRect
    let knob: CGFloat
    let night: CGFloat
    let effort: CGFloat
    let clock: CGFloat
    let spin: CGFloat
    let grains: [NightGrain]

    private static let star = Path { path in
        path.move(to: CGPoint(x: 0, y: -0.83))
        for (to, by) in [
            (CGPoint(x: 0.83, y: 0), CGPoint(x: 0.1, y: -0.1)), (CGPoint(x: 0, y: 0.83), CGPoint(x: 0.1, y: 0.1)),
            (CGPoint(x: -0.83, y: 0), CGPoint(x: -0.1, y: 0.1)), (CGPoint(x: 0, y: -0.83), CGPoint(x: -0.1, y: -0.1)),
        ] { path.addQuadCurve(to: to, control: by) }
    }
    /// A light that ends without an edge.
    private static let falloff = (0...8).map { (at: Double($0) / 8, light: pow(max(0, cos(Double($0) / 8 * .pi / 2)), 2.6)) }

    private nonisolated struct Star {
        let x, y, radius, light, phase, chance: CGFloat
    }

    private static let stars: [Star] = {
        var dice = Dice(seed: 23)
        return (0..<80).map { _ in
            Star(
                x: dice.roll(), y: dice.roll(), radius: 0.4 + dice.roll() * 0.8, light: 0.2 + dice.roll() * 0.6, phase: dice.roll() * 9,
                chance: dice.roll())
        }
    }()

    /// Dots about as bright are filled in one go: hundreds of fills would not fit in a frame.
    private nonisolated struct Shades {
        private static let steps = 32
        private var paths = [Path](repeating: Path(), count: steps + 1)

        mutating func add(_ at: CGPoint, _ radius: CGFloat, _ light: CGFloat) {
            let shade = Int((clamp(light) * CGFloat(Self.steps)).rounded())
            if shade > 0 { paths[shade].addEllipse(in: CGRect(x: at.x - radius, y: at.y - radius, width: 2 * radius, height: 2 * radius)) }
        }

        func fill(_ pen: GraphicsContext, _ color: Color) {
            for (at, path) in paths.enumerated() where !path.isEmpty {
                pen.fill(path, with: .color(color.opacity(Double(at) / Double(Self.steps))))
            }
        }
    }

    private var middle: CGPoint { CGPoint(x: knob, y: bar.midY) }
    private var lit: CGFloat { night * mix(0.5, 1, effort) }
    private var breath: CGFloat { 0.5 + 0.5 * sin(clock * 1.15) }

    /// Each one comes up at an effort of its own and over a long stretch, so that none switches on.
    private func share(_ chance: CGFloat) -> CGFloat { smooth((effort * 1.25 - chance) / 0.5 + 0.4) }

    private func glow(_ pen: GraphicsContext, _ at: CGPoint, _ radius: CGFloat, _ light: CGFloat, flat: CGFloat = 1) {
        var pen = pen
        pen.translateBy(x: at.x, y: at.y)
        pen.scaleBy(x: 1, y: flat)
        let stops = Self.falloff.map { Gradient.Stop(color: .frost.opacity($0.light * clamp(light)), location: $0.at) }
        pen.fill(
            Path(ellipseIn: CGRect(x: -radius, y: -radius, width: 2 * radius, height: 2 * radius)),
            with: .radialGradient(Gradient(stops: stops), center: .zero, startRadius: 0, endRadius: radius))
    }

    func paintSky(_ pen: GraphicsContext, _ size: CGSize) {
        pen.fill(Path(CGRect(origin: .zero, size: size)), with: .color(Color(hex: 0x1b1c20).opacity(night)))
        var shades = Shades()
        for star in Self.stars {
            let light = star.light * night * share(star.chance) * (0.6 + 0.4 * sin(clock * 1.1 + star.phase))
            shades.add(CGPoint(x: star.x * size.width, y: star.y * size.height), star.radius, light)
        }
        shades.fill(pen, .white)
        var light = pen
        light.blendMode = .plusLighter
        glow(light, middle, 150, lit * (0.27 + 0.04 * breath), flat: 0.8)
    }

    func paintRiver(_ pen: GraphicsContext) {
        let radius = NightSpot.knobSize / 2 - 0.2
        var free = pen
        free.clip(
            to: Path(ellipseIn: CGRect(x: middle.x - radius, y: middle.y - radius, width: 2 * radius, height: 2 * radius)), options: .inverse)
        var light = free
        light.blendMode = .plusLighter
        var inBar = light
        inBar.clip(to: Path(roundedRect: bar, cornerRadius: bar.height / 2))
        glow(inBar, CGPoint(x: knob - 46, y: bar.midY), 190, lit * 0.4, flat: 0.15)
        paintGrains(free)
        glow(light, middle, 42, lit * (0.4 + 0.06 * breath))
        paintFlights(pen)
    }

    private func paintGrains(_ pen: GraphicsContext) {
        var white = Shades(), frost = Shades()
        for (at, grain) in grains.enumerated() {
            guard let place = grain.place else { continue }
            let light = grain.seen * night * share(grain.chance) * grain.light * mix(0.72, 1.05, effort)
            if light < 0.01 { continue }
            let twinkle = pow(0.5 + 0.5 * sin(clock * grain.pace + grain.phase), 2)
            if at % 14 == 0 {
                fillStar(pen, place, 4.6, .white.opacity(light * (0.25 + 0.75 * twinkle)))
            } else if grain.chance > 0.6 {
                frost.add(place, grain.radius, light * (0.4 + 0.6 * twinkle))
            } else {
                white.add(place, grain.radius, light * (0.4 + 0.6 * twinkle))
            }
        }
        white.fill(pen, .white)
        frost.fill(pen, .frost)
    }

    /// One star by High, which parts into three by Max.
    private func paintFlights(_ pen: GraphicsContext) {
        let open = smooth((effort - 0.36) / 0.64)
        for one in (0..<3).reversed() {
            let n = CGFloat(one)
            let light = night * (one == 0 ? 1 : smooth(open * 6))
            if light < 0.01 { continue }
            let tilt = -0.42 + n * 0.5 * open
            var tail = Shades()
            for step in (0...20).reversed() {
                let back = CGFloat(step), angle = spin - n * 2.1 * open - back * mix(0.036, 0.052, effort)
                let x = cos(angle) * (35 + n * 5 * open), y = sin(angle) * (10 + n * 3 * open)
                let place = CGPoint(x: middle.x + x * cos(tilt) - y * sin(tilt), y: middle.y + x * sin(tilt) + y * cos(tilt))
                // The far half of its way is behind the moon.
                let seen = sin(angle) > 0 ? 1 : clamp((hypot(place.x - middle.x, place.y - middle.y) - 21) / 4)
                if step > 0 {
                    tail.add(place, 1.3 * (1 - back / 22), 0.5 * (1 - back / 21) * light * seen)
                } else {
                    tail.fill(pen, .frost)
                    fillStar(pen, place, 6, .frost.opacity(light * seen))
                }
            }
        }
    }

    private func fillStar(_ pen: GraphicsContext, _ at: CGPoint, _ radius: CGFloat, _ color: Color) {
        pen.fill(Self.star.applying(CGAffineTransform(translationX: at.x, y: at.y).scaledBy(x: radius, y: radius)), with: .color(color))
    }
}
