import FeresaLink
import SwiftUI

/// The chat's lines bend, stretch and fall into a black hole that grows with them. Once all of them are in, it falls in
/// on itself, and the light that is left shoots to the finished line and becomes its mark.
private nonisolated struct BlackHole {
    static let height: CGFloat = 62
    /// From the right end to its middle.
    static let inset: CGFloat = 40
    static let coming = 0.8
    /// The last lines fall in once the agent says that it is done.
    static let rush = 0.5
    static let fall = 0.95
    /// The part of the fall after which the light has almost reached the mark.
    static let arrives = 0.58
    static let mark: CGFloat = 3.1
    /// How much has fallen in on the still picture, where only the count tells the progress.
    static let stillPart: CGFloat = 0.4
    /// When its disc is as the mark shows it.
    static let markTime = 1.0

    private struct Words {
        let row: CGFloat, from: CGFloat, length: CGFloat, tone: CGFloat
    }

    private static let span: CGFloat = 1100
    private static let words: [Words] = {
        var dice = Dice(seed: 23)
        var all: [Words] = []
        for row in 0..<7 {
            var x = dice.roll() * 12
            while x < span {
                let length = 5 + pow(dice.roll(), 1.5) * 24
                all.append(Words(row: CGFloat(row), from: x, length: min(length, span - x), tone: dice.roll()))
                x += length + (dice.roll() < 0.13 ? 16 + dice.roll() * 26 : 4)
            }
        }
        return all
    }()

    private static func radius(_ part: CGFloat) -> CGFloat { 3 + 9.5 * pow(part, 0.7) }

    /// The lines from `left` on and the hole at `hole`, `part` of them in it. `came` counts from 0 to 1 as all of it
    /// shows, and without a `time` nothing moves.
    static func paintLines(_ pen: GraphicsContext, left: CGFloat, hole: CGPoint, part: CGFloat, came: CGFloat, time: Double?) {
        let full = max(1, hole.x - left), tail = full * (1 - part * 1.02), pull = 96 + 70 * part
        let moved = CGFloat(time ?? 0) * 13 + part * 420
        for one in words {
            var away = (one.from - moved).truncatingRemainder(dividingBy: span)
            if away < 0 { away += span }
            let light = clamp((tail - away) / 46) * clamp((came * 1.5 - away / full) * 3)
            if light <= 0 { continue }
            let off = (one.row - 3) * 7.2, steps = away < 130 ? 9 : 2
            var path = Path()
            for step in 0...steps {
                let straight = min(tail, away + one.length * CGFloat(step) / CGFloat(steps))
                let far = straight < pull ? pull * pow(straight / pull, 1.75) : straight
                let dx = -max(far, 0.5), dy = off * mix(0.12, 1, pow(clamp(far / pull), 0.62))
                let reach = hypot(dx, dy), turn = 2.6 * pow(14 / (reach + 7), 2)
                let to = CGPoint(
                    x: hole.x + dx * cos(turn) - dy * sin(turn),
                    y: hole.y + (dx * sin(turn) + dy * cos(turn)) * (reach < 40 ? mix(0.55, 1, reach / 40) : 1))
                if step == 0 { path.move(to: to) } else { path.addLine(to: to) }
            }
            let near = clamp(1 - away / 170)
            let color: Color = one.tone > 0.85 || near > 0.45
                ? .frost.opacity(clamp((0.35 + 0.55 * near + one.tone * 0.1) * light))
                : .white.opacity(clamp((0.13 + one.tone * 0.25 + near * 0.35) * light))
            pen.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: mix(2.2, 1.1, near), lineCap: .round))
        }
        let breath = time.map { 1 + 0.025 * sin($0 * 3) } ?? 1
        paintHole(pen, hole, radius(part) * came * breath, time: time ?? 2, light: came)
    }

    static func paintHole(_ pen: GraphicsContext, _ at: CGPoint, _ r: CGFloat, time: Double, light: CGFloat) {
        if r < 0.3 { return }
        paintGlow(pen, at, r * 4, 0.36 * light)
        var hole = pen
        hole.translateBy(x: at.x, y: at.y)
        paintDisc(hole, r, time, light, front: false)
        for (far, width, strength) in [(1.42, 0.13, 0.3), (1.25, 0.16, 0.55)] as [(CGFloat, CGFloat, CGFloat)] {
            let shade = Gradient(stops: [
                .init(color: .white.opacity(strength * light), location: 0),
                .init(color: .frost.opacity(strength * 0.35 * light), location: 0.55),
                .init(color: .frost.opacity(strength * 0.6 * light), location: 1),
            ])
            hole.stroke(
                circle(r * far),
                with: .linearGradient(shade, startPoint: CGPoint(x: 0, y: -r * far), endPoint: CGPoint(x: 0, y: r * far)),
                lineWidth: r * width)
        }
        hole.fill(circle(r * 1.1), with: .color(Color(hex: 0x060708)))
        hole.stroke(circle(r * 1.1), with: .color(.white.opacity(0.95 * light)), lineWidth: max(0.7, r * 0.09))
        paintDisc(hole, r, time, light, front: true)
    }

    /// The half of the disc that is before the hole or behind it.
    private static func paintDisc(_ pen: GraphicsContext, _ r: CGFloat, _ time: Double, _ light: CGFloat, front: Bool) {
        var pen = pen
        pen.rotate(by: .radians(-0.16))
        let start = front ? 0 : Double.pi
        for ring in 0..<7 {
            let n = CGFloat(ring), far = r * (1.5 + n * 0.24), strength = light * (0.95 - n * 0.12)
            func arc(from: Double, to: Double) -> Path {
                Path {
                    $0.addRelativeArc(
                        center: .zero, radius: 1, startAngle: .radians(from), delta: .radians(to - from),
                        transform: CGAffineTransform(scaleX: far, y: far * 0.2))
                }
            }
            let shade = Gradient(stops: [
                .init(color: .white.opacity(strength), location: 0),
                .init(color: .frost.opacity(strength * 0.8), location: 0.45),
                .init(color: Color(hex: 0x7096b8).opacity(strength * 0.55), location: 1),
            ])
            pen.stroke(
                arc(from: start, to: start + .pi),
                with: .linearGradient(shade, startPoint: CGPoint(x: -far, y: 0), endPoint: CGPoint(x: far, y: 0)), lineWidth: r * 0.15)
            let turn = (time * (3.4 - Double(ring) * 0.3) + Double(ring) * 2.1).truncatingRemainder(dividingBy: 2 * .pi)
            if front == (turn < .pi) {
                pen.stroke(arc(from: turn, to: min(turn + 0.7, start + .pi)), with: .color(.white.opacity(light * 0.9)), lineWidth: r * 0.1)
            }
        }
    }

    /// `part` counts from 0 to 1, from the hole with everything in it to the mark at `mark`.
    static func paintFall(_ pen: GraphicsContext, hole: CGPoint, mark: CGPoint, part: CGFloat, time: Double) {
        let falls = smooth(part / 0.2), flies = smooth((part - 0.2) / 0.62), born = smooth((part - 0.8) / 0.2)
        if falls < 1 { paintHole(pen, hole, radius(1) * (1 - falls), time: time, light: 1) }
        let wave = clamp((part - 0.14) / 0.4)
        if wave > 0, wave < 1 {
            var ring = pen
            ring.translateBy(x: hole.x, y: hole.y)
            ring.rotate(by: .radians(-0.16))
            let out = 1 - pow(1 - wave, 3)
            ring.stroke(
                Path(ellipseIn: CGRect(x: -74 * out, y: -27 * out, width: 148 * out, height: 54 * out)),
                with: .color(.frost.opacity(0.8 * (1 - wave))), lineWidth: 2.5 * (1 - wave) + 0.4)
        }
        let at = CGPoint(x: mix(hole.x, mark.x, flies), y: mix(hole.y, mark.y, flies)), speed = sin(flies * .pi)
        if speed > 0.02 {
            var tail = pen
            tail.translateBy(x: at.x, y: at.y)
            tail.rotate(by: .radians(atan2(hole.y - mark.y, hole.x - mark.x)))
            let length = 170 * speed
            let streak = Path { $0.addLines([CGPoint(x: 0, y: -2.6), CGPoint(x: length, y: 0), CGPoint(x: 0, y: 2.6)]) }
            tail.fill(
                streak,
                with: .linearGradient(
                    Gradient(colors: [.frost.opacity(speed), .frost.opacity(0)]), startPoint: .zero, endPoint: CGPoint(x: length, y: 0)))
        }
        paintGlow(pen, at, 32, 0.7 * falls * (1 - born))
        pen.fill(
            Path(ellipseIn: CGRect(x: at.x - 2.6, y: at.y - 2.6, width: 5.2, height: 5.2)), with: .color(.white.opacity(falls * (1 - born))))
        if born > 0 { paintHole(pen, mark, Self.mark * born, time: markTime, light: 0.95) }
    }

    private static func paintGlow(_ pen: GraphicsContext, _ at: CGPoint, _ r: CGFloat, _ light: CGFloat) {
        if light <= 0 { return }
        let shade = Gradient(stops: [
            .init(color: .frost.opacity(light), location: 0), .init(color: .frost.opacity(light * 0.35), location: 0.4),
            .init(color: .frost.opacity(0), location: 1),
        ])
        pen.fill(
            Path(ellipseIn: CGRect(x: at.x - r, y: at.y - r, width: 2 * r, height: 2 * r)),
            with: .radialGradient(shade, center: at, startRadius: 0, endRadius: r))
    }

    private static func circle(_ r: CGFloat) -> Path { Path(ellipseIn: CGRect(x: -r, y: -r, width: 2 * r, height: 2 * r)) }
}

private nonisolated func clamp(_ n: CGFloat) -> CGFloat { max(0, min(1, n)) }
private nonisolated func smooth(_ n: CGFloat) -> CGFloat { clamp(n) * clamp(n) * (3 - 2 * clamp(n)) }
private nonisolated func mix(_ a: CGFloat, _ b: CGFloat, _ part: CGFloat) -> CGFloat { a + (b - a) * part }

/// How often what moves here is drawn, in seconds.
private nonisolated let pace = 1.0 / 30
/// How far the drawing reaches past its card, for its glow: up to the edge of the screen.
private nonisolated let rim: CGFloat = 18
private nonisolated let pad: CGFloat = 16

/// A compaction on the screen, for the finished line that takes its place.
private struct LiveHole {
    /// By chat.
    static var all: [String: LiveHole] = [:]

    let compacting: Compacting
    /// When the card came into view.
    let began: Date
    let size: CGSize
}

extension Compacting {
    /// The finished line comes a moment before word that nothing compacts any more.
    func isOver(in rows: [Row]) -> Bool {
        guard let last = rows.last(where: { if case .notice(_, _, .compaction, _) = $0.body { true } else { false } }) else { return false }
        return last.atMs >= startedMs
    }

    fileprivate func elapsed(at date: Date) -> Int64 { max(0, Int64(date.timeIntervalSince1970 * 1000) - startedMs) }
    fileprivate func progress(at date: Date) -> CompactProgress { compactProgress(compacting: self, elapsedMs: elapsed(at: date)) }
}

/// A compaction under way: the count falls as the chat's lines do.
struct CompactingCard: View {
    let compacting: Compacting
    let thread: String
    @Environment(\.accessibilityReduceMotion) private var still
    @Environment(\.scenePhase) private var phase
    @State private var began = Date.now
    @State private var inView = true
    @State private var shown = false
    @State private var size: CGSize?

    var body: some View {
        VStack(spacing: 14) {
            TimelineView(.periodic(from: .now, by: 0.25)) { now in CompactHead(compacting: compacting, now: now.date) }
            Color.clear.frame(height: BlackHole.height)
        }
        .padding(pad)
        .overlay { lines.padding(-rim) }
        .surface()
        .accessibilityElement()
        .accessibilityLabel("Compacting the conversation")
        .onScrollVisibilityChange(threshold: 0.01) { inView = $0 }
        .onGeometryChange(for: CGSize.self) { $0.size } action: {
            size = $0
            keepPlace()
        }
        .onAppear {
            shown = true
            keepPlace()
        }
        .onDisappear {
            shown = false
            // Its finished line may come a moment after it.
            Task { [thread, began] in
                try? await Task.sleep(for: .seconds(0.6))
                if !shown, LiveHole.all[thread]?.began == began { LiveHole.all[thread] = nil }
            }
        }
    }

    private func keepPlace() {
        if let size { LiveHole.all[thread] = LiveHole(compacting: compacting, began: began, size: size) }
    }

    private var lines: some View {
        TimelineView(.animation(minimumInterval: still ? 1 : pace, paused: !inView || phase != .active)) { now in
            let fraction = compacting.progress(at: now.date).fraction
            let time = now.date.timeIntervalSince(began)
            Canvas(rendersAsynchronously: true) { [still] pen, size in
                BlackHole.paintLines(
                    pen, left: rim + pad,
                    hole: CGPoint(x: size.width - rim - BlackHole.inset, y: size.height - rim - pad - BlackHole.height / 2),
                    part: still ? BlackHole.stillPart : fraction,
                    came: still ? 1 : 1 - pow(1 - clamp(time / BlackHole.coming), 3), time: still ? nil : time)
            }
        }
        .allowsHitTesting(false)
    }
}

private struct CompactHead: View {
    let compacting: Compacting
    let now: Date

    var body: some View {
        let tokens = compacting.progress(at: now).tokens.map { shortTokens(tokens: $0) + " tokens" }
        HStack {
            Text("Compacting").type(16, .semibold).foregroundStyle(Color.text1)
            Spacer()
            Text([tokens, clock(ms: UInt64(compacting.elapsed(at: now)))].compactMap(\.self).joined(separator: " · "))
                .type(14)
                .monospacedDigit()
                .foregroundStyle(Color.text3)
        }
    }
}

/// "Compacted 522k → 35k tokens · 14s", with the black hole the chat fell into. Where its card was on the screen until
/// now, it keeps the card's place while the hole turns into its mark.
struct CompactedLine: View {
    let compacted: Compacted
    let thread: String
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var landing: Landing?
    @State private var cardShows = true
    @State private var wordsShow = false
    @State private var mark = CGPoint(x: 9, y: 9)

    private struct Landing {
        let live: LiveHole
        let began = Date.now
    }

    init(compacted: Compacted, at ms: Int64, thread: String) {
        (self.compacted, self.thread) = (compacted, thread)
        // An older line can join the page meanwhile, as the reader scrolls up.
        let live = LiveHole.all[thread].flatMap { ms >= $0.compacting.startedMs ? $0 : nil }
        _landing = State(initialValue: live.map { Landing(live: $0) })
    }

    var body: some View {
        HStack(spacing: 9) {
            Canvas { pen, size in
                BlackHole.paintHole(
                    pen, CGPoint(x: size.width / 2, y: size.height / 2), BlackHole.mark, time: BlackHole.markTime, light: 0.95)
            }
            .padding(-5)
            .frame(width: 18, height: 18)
            .opacity(landing == nil ? 1 : 0)
            .animation(nil, value: landing == nil)
            .onGeometryChange(for: CGPoint.self) {
                let place = $0.frame(in: .named("landing"))
                return CGPoint(x: place.midX, y: place.midY)
            } action: { mark = $0 }
            .accessibilityHidden(true)
            Text(compactedWords(compacted: compacted)).opacity(landing == nil || wordsShow ? 1 : 0)
        }
        .type(15)
        .monospacedDigit()
        .foregroundStyle(Color.text3)
        .frame(width: landing?.live.size.width, height: landing?.live.size.height, alignment: .topLeading)
        .background {
            if let landing {
                CompactHead(compacting: landing.live.compacting, now: landing.began)
                    .padding(pad)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .surface()
                    .opacity(cardShows ? 1 : 0)
                    .accessibilityHidden(true)
            }
        }
        .overlay { if let landing { fall(landing).padding(-rim).transition(.identity) } }
        .coordinateSpace(.named("landing"))
        .task {
            guard landing != nil else { return }
            LiveHole.all[thread] = nil
            if still { return landing = nil }
            try? await Task.sleep(for: .seconds(BlackHole.rush))
            withAnimation(.easeOut(duration: 0.4)) { cardShows = false }
            try? await Task.sleep(for: .seconds(BlackHole.fall * BlackHole.arrives))
            withAnimation(.easeOut(duration: 0.35)) { wordsShow = true }
            try? await Task.sleep(for: .seconds(BlackHole.fall * (1 - BlackHole.arrives)))
            withAnimation(.glide) { landing = nil }
        }
    }

    private func fall(_ landing: Landing) -> some View {
        let from = landing.live.compacting.progress(at: landing.began).fraction
        return TimelineView(.animation(minimumInterval: pace)) { now in
            let passed = now.date.timeIntervalSince(landing.began), time = now.date.timeIntervalSince(landing.live.began)
            Canvas(rendersAsynchronously: true) { [mark] pen, size in
                let hole = CGPoint(x: size.width - rim - BlackHole.inset, y: size.height - rim - pad - BlackHole.height / 2)
                let part = clamp((passed - BlackHole.rush) / BlackHole.fall)
                if part == 0 {
                    BlackHole.paintLines(
                        pen, left: rim + pad, hole: hole, part: mix(from, 1, smooth(passed / BlackHole.rush)), came: 1, time: time)
                } else {
                    BlackHole.paintFall(pen, hole: hole, mark: CGPoint(x: mark.x + rim, y: mark.y + rim), part: part, time: time)
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}
