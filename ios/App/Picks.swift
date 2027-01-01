import FeresaLink
import SwiftUI
import UIKit

/// A control that opens a panel to pick a value from. The panel stands in a window of its own over the app, as a sheet
/// or a cover would take the keyboard from the field that is being written in.
struct PickButton<Words: View, Panel: View>: View {
    var opens = PanelSpot.Way.up
    /// At the design's text size; never wider than the screen.
    let width: CGFloat
    /// Whether the panel is open.
    @ViewBuilder let words: (Bool) -> Words
    /// Closes the panel.
    @ViewBuilder let panel: (@escaping () -> Void) -> Panel
    @Environment(Model.self) private var model
    @Environment(\.isEnabled) private var enabled
    @State private var isOpen = false
    @AccessibilityFocusState private var focused: Bool
    @ScaledMetric(relativeTo: .body) private var scale = 1.0

    var body: some View {
        Button { isOpen = true } label: { words(isOpen) }
            .accessibilityFocused($focused)
            .background {
                PanelAnchor(isOpen: isOpen, atOnce: model.lock.covers, opens: opens, width: width * scale) {
                    panel(close).environment(model)
                } close: { close() }
            }
            .onChange(of: enabled) { _, now in if !now { isOpen = false } }
            // Nothing may stand over the cover, over a page that came by itself or over what asks the owner.
            .onChange(of: model.lock.covers) { isOpen = false }
            .onChange(of: model.asking != nil) { isOpen = false }
            .onDisappear { isOpen = false }
    }

    private func close() {
        isOpen = false
        focused = true
    }
}

/// Where a panel has to be, in the window's own points.
struct PanelSpot {
    enum Way {
        /// Over the control, which stands on the keyboard or the page's end.
        case up
        /// Under the control while there is room, and in line with its end.
        case down
    }

    let control: CGRect
    let window: CGSize
    let insets: UIEdgeInsets
    let way: Way
    let width: CGFloat

    private static let gap: CGFloat = 10
    private static let side: CGFloat = 16

    private var above: CGFloat { control.minY - Self.gap - insets.top - 4 }
    private var below: CGFloat { window.height - control.maxY - Self.gap - max(insets.bottom, Self.gap) }
    var room: CGFloat { max(way == .up ? above : max(above, below), 0) }
    var shownWidth: CGFloat { min(width, window.width - 2 * Self.side) }

    var left: CGFloat {
        let at = way == .up ? control.minX - 8 : control.maxX - shownWidth
        return min(max(at, Self.side), window.width - Self.side - shownWidth)
    }

    func isBelow(height: CGFloat) -> Bool { way == .down && (height <= below || below >= above) }
    func top(below isBelow: Bool) -> CGFloat { isBelow ? control.maxY + Self.gap : control.minY - Self.gap - room }

    /// The point it pops from.
    func origin(below isBelow: Bool) -> UnitPoint {
        let middle = way == .up ? control.midX : control.maxX - 40
        return UnitPoint(x: min(max((middle - left) / shownWidth, 0), 1), y: isBelow ? 0 : 1)
    }
}

private struct PanelAnchor<Panel: View>: UIViewRepresentable {
    let isOpen: Bool
    let atOnce: Bool
    let opens: PanelSpot.Way
    let width: CGFloat
    @ViewBuilder let panel: () -> Panel
    let close: () -> Void

    func makeCoordinator() -> PanelWindow<Panel> { PanelWindow() }

    func makeUIView(context: Context) -> UIView {
        let view = AnchorView()
        view.left = { [weak panel = context.coordinator] in panel?.close(atOnce: false) }
        view.isUserInteractionEnabled = false
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {
        if isOpen {
            context.coordinator.show(panel(), over: view, opens: opens, width: width, close: close)
        } else {
            context.coordinator.close(atOnce: atOnce)
        }
    }

    static func dismantleUIView(_ view: UIView, coordinator: PanelWindow<Panel>) { coordinator.close(atOnce: false) }
}

/// SwiftUI can keep a control that it has taken off the page, and then never says that it went.
private final class AnchorView: UIView {
    var left: () -> Void = {}

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil { left() }
    }
}

@Observable private final class PanelState {
    var isShown = false
}

private final class PanelWindow<Panel: View> {
    private final class Window: UIWindow {
        /// The field that is written in would lose the keyboard to it.
        override var canBecomeKey: Bool { false }
    }

    private var window: Window?
    private var state = PanelState()
    private var spot: PanelSpot?

    func show(_ panel: Panel, over control: UIView, opens: PanelSpot.Way, width: CGFloat, close: @escaping () -> Void) {
        if let spot, let host = window?.rootViewController as? UIHostingController<PanelPage<Panel>> {
            host.rootView = PanelPage(state: state, spot: spot, close: close, panel: panel)
            return
        }
        guard let under = control.window, let scene = under.windowScene else { return }
        // Kept while it is open: the control can change its width with what is picked.
        let spot = PanelSpot(
            control: control.convert(control.bounds, to: nil), window: under.bounds.size, insets: under.safeAreaInsets,
            way: opens, width: width)
        let window = Window(windowScene: scene)
        state = PanelState()
        window.windowLevel = .normal + 1
        window.overrideUserInterfaceStyle = .dark
        window.accessibilityViewIsModal = true
        let host = UIHostingController(rootView: PanelPage(state: state, spot: spot, close: close, panel: panel))
        host.view.backgroundColor = .clear
        window.rootViewController = host
        window.isHidden = false
        (self.window, self.spot) = (window, spot)
        UIAccessibility.post(notification: .screenChanged, argument: nil)
    }

    func close(atOnce: Bool) {
        guard let window else { return }
        (self.window, spot) = (nil, nil)
        if atOnce { return window.isHidden = true }
        window.isUserInteractionEnabled = false
        withAnimation(.easeIn(duration: 0.14)) { state.isShown = false } completion: {
            window.isHidden = true
            UIAccessibility.post(notification: .screenChanged, argument: nil)
        }
    }
}

private struct PanelPage<Panel: View>: View {
    let state: PanelState
    let spot: PanelSpot
    let close: () -> Void
    let panel: Panel
    @State private var height: CGFloat = 0
    @State private var leaves = false
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        let isBelow = spot.isBelow(height: height)
        ZStack(alignment: .topLeading) {
            Color.clear
                .contentShape(.rect)
                .onTapGesture(perform: close)
                .accessibilityElement()
                .accessibilityLabel("Close")
                .accessibilityAddTraits(.isButton)
                .accessibilitySortPriority(-1)
            panel
                .frame(width: spot.shownWidth)
                .background {
                    RoundedRectangle(cornerRadius: 26, style: .continuous).fill(Color(hex: 0x282828))
                        .shadow(color: .black.opacity(0.6), radius: 24, y: 14)
                }
                .overlay { RoundedRectangle(cornerRadius: 26, style: .continuous).strokeBorder(.white.opacity(0.14)).allowsHitTesting(false) }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
                .scaleEffect(state.isShown || still ? 1 : leaves ? 0.92 : 0.82, anchor: spot.origin(below: isBelow))
                .animation(.easeOut(duration: 0.1)) { $0.opacity(state.isShown ? 1 : 0) }
                .frame(height: spot.room, alignment: isBelow ? .top : .bottom)
                .offset(x: spot.left, y: spot.top(below: isBelow))
        }
        .ignoresSafeArea()
        .foregroundStyle(Color.text1)
        .accessibilityAction(.escape, close)
        .task {
            // Its height is known only after the first layout, and decides the side it pops from.
            await Task.yield()
            withAnimation(still ? .easeOut(duration: 0.15) : .pop) { state.isShown = true }
            leaves = true
        }
    }
}

// MARK: What is in a panel

/// Rows to pick one from, with what stays in view under them when they scroll.
private struct PickRows<Foot: View>: View {
    var title: String?
    let choices: [Choice]
    let picked: String?
    let pick: (String) -> Void
    @ViewBuilder let foot: Foot
    @Environment(\.isNight) private var isNight

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let title { PanelTitle(text: title) }
            ViewThatFits(in: .vertical) {
                rows
                ScrollViewReader { scroll in
                    ScrollView { rows }
                        .scrollIndicatorsFlash(onAppear: true)
                        .onAppear { if let picked { scroll.scrollTo(picked, anchor: .center) } }
                }
                .clipShape(.rect(cornerRadius: 18, style: .continuous))
            }
            foot
        }
        .padding(8)
    }

    private var rows: some View {
        VStack(spacing: 0) {
            ForEach(choices, id: \.id) { choice in
                let on = choice.id == picked
                Button { pick(choice.id) } label: {
                    HStack(spacing: 10) {
                        Text(choice.label).type(17, on ? .medium : .regular).multilineTextAlignment(.leading).lineLimit(2)
                        Spacer(minLength: 0)
                        Icon(.check, size: 19).opacity(on ? 1 : 0)
                    }
                    .foregroundStyle(on ? .white : Color(hex: 0xc6c6c6))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .frame(minHeight: 46)
                    .background(!on ? .clear : isNight ? .white.opacity(0.1) : Color(hex: 0x3a3a3a), in: .rect(cornerRadius: 18, style: .continuous))
                }
                .buttonStyle(SurfaceButton())
                .accessibilityAddTraits(on ? .isSelected : [])
                .id(choice.id)
            }
        }
    }
}

private struct PanelTitle: View {
    let text: String
    var value: String?
    @Environment(\.isNight) private var isNight

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(text.uppercased()).type(13, .semibold).tracking(0.65).foregroundStyle(Color(hex: 0xa6a6a6))
            Spacer(minLength: 0)
            if let value { Text(value).type(14, .medium).foregroundStyle(isNight ? Color.frost : .text1) }
        }
        .lineLimit(1)
        .padding(.init(top: 8, leading: 12, bottom: 6, trailing: 12))
        .accessibilityElement()
        .accessibilityLabel(text)
        .accessibilityAddTraits(.isHeader)
    }
}

/// A list where one tap picks and closes.
struct PickList: View {
    let choices: [Choice]
    let picked: String?
    let pick: (String) -> Void
    let close: () -> Void
    @State private var tapped: String?

    var body: some View {
        PickRows(choices: choices, picked: tapped ?? picked) { id in
            guard tapped == nil else { return }
            tapped = id
            if id != picked { pick(id) }
            Task {
                // Long enough to see the mark move.
                try? await Task.sleep(for: .milliseconds(110))
                close()
            }
        } foot: {}
        .sensoryFeedback(.selection, trigger: tapped)
    }
}

/// The models, and how much effort the picked one takes. It stays open, so that both can be set.
struct ModelPicks: View {
    struct Pick: Equatable {
        var model: String?
        var effort: String?
    }

    let models: [ModelChoice]
    /// As the device last said it.
    let now: Pick
    let pick: (Pick) -> Void
    /// What was picked here, until the device says the same.
    @State private var wanted: Pick?
    /// The level under the finger, which is told once it is let go.
    @State private var dragged: String?
    @State private var spot: NightSpot?
    @State private var sky = NightSky()
    @State private var runs = true
    @Environment(\.accessibilityReduceMotion) private var still

    /// A device keeps the effort of before with a model that takes none.
    private var told: Pick { Pick(model: now.model, effort: takes(now.model).isEmpty ? nil : now.effort) }
    private var shown: Pick { wanted ?? told }
    private var model: ModelChoice? { models.first { $0.id == shown.model } }
    private var effort: String? { model?.efforts.isEmpty == false ? dragged ?? shown.effort : nil }

    var body: some View {
        PickRows(
            title: "Model", choices: models.map { Choice(id: $0.id, label: $0.label) }, picked: shown.model
        ) { id in
            guard id != shown.model else { return }
            let level = shown.effort ?? now.effort
            put(Pick(model: id, effort: takes(id).contains { $0.id == level } ? level : nil))
        } foot: {
            // One without levels shows another's, so that nothing moves.
            if let levels = ([model?.efforts ?? []] + models.map(\.efforts)).first(where: { !$0.isEmpty }) {
                EffortSlider(
                    levels: levels, picked: shown.effort, missing: model?.efforts.isEmpty == true ? model?.label : nil,
                    dragged: $dragged, spot: $spot, sky: sky, runs: runs
                ) { put(Pick(model: shown.model, effort: $0)) }
            }
        }
        .modifier(EffortNight(isOn: isNight, sky: sky, spot: spot, runs: runs))
        .clipShape(.rect(cornerRadius: 26, style: .continuous))
        .sensoryFeedback(.selection, trigger: shown.model)
        .onChange(of: told) {
            // Without an effort the device picks one itself.
            if told == wanted || wanted?.effort == nil && told.model == wanted?.model { wanted = nil }
        }
        .onChange(of: still, initial: true) { sky.stands = still }
        .task(id: Going(spot: spot, still: still)) {
            runs = !still
            guard !still, !isNight else { return }
            // By then the knob is there and the last light is gone.
            try? await Task.sleep(for: .seconds(2.5))
            if !Task.isCancelled { runs = false }
        }
        .task(id: wanted) {
            guard wanted != nil else { return }
            // The device may have refused it, or picked another effort with the model.
            try? await Task.sleep(for: .seconds(4))
            if !Task.isCancelled { wanted = nil }
        }
    }

    private struct Going: Equatable {
        let spot: NightSpot?
        let still: Bool
    }

    private var isNight: Bool { EffortNight.light(of: effort) > 0 }

    private func takes(_ model: String?) -> [Choice] { models.first { $0.id == model }?.efforts ?? [] }

    private func put(_ new: Pick) {
        wanted = new
        pick(new)
    }
}

/// The levels of effort on a line, to drag along or tap.
private struct EffortSlider: View {
    let levels: [Choice]
    let picked: String?
    /// The model that takes none.
    let missing: String?
    @Binding var dragged: String?
    /// Where the night over the panel finds it.
    @Binding var spot: NightSpot?
    let sky: NightSky
    let runs: Bool
    let pick: (String) -> Void
    @State private var bar = CGRect.zero
    /// It lets go by itself when iOS takes the touch away.
    @GestureState private var finger: CGFloat?

    private static let knob = NightSpot.knobSize
    private var at: Int? { levels.firstIndex { $0.id == dragged ?? picked } }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PanelTitle(text: "Effort", value: words)
                .accessibilityHidden(true)
            track
                .opacity(missing == nil ? 1 : 0.35)
                .disabled(missing != nil)
                .accessibilityElement()
                .accessibilityLabel("Effort")
                .accessibilityValue(words)
                .accessibilityAdjustableAction { way in
                    guard missing == nil else { return }
                    let next = (at ?? 0) + (way == .increment ? 1 : -1)
                    if levels.indices.contains(next) { pick(levels[next].id) }
                }
        }
        .padding(.top, 2)
        .sensoryFeedback(.selection, trigger: at) { _, now in now != nil && missing == nil }
    }

    private var words: String { missing.map { "Not with \($0)" } ?? at.map { levels[$0].label } ?? "Default" }

    private var track: some View {
        Color.clear.frame(height: 36)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(NightSpot.space)) } action: { bar = $0 }
            .overlay {
                if let spot {
                    TimelineView(.animation(paused: !runs)) { now in
                        let (knob, night) = sky.bar(at: now.date, spot)
                        EffortBar(spot: spot, knob: knob - spot.bar.minX, part: spot.part(of: knob), night: night)
                    }
                }
            }
            .frame(maxWidth: .infinity, minHeight: 60)
            .contentShape(.rect)
            .onChange(of: now, initial: true) { _, now in spot = now }
            .gesture(
                DragGesture(minimumDistance: 0)
                    .updating($finger) { now, finger, _ in finger = now.location.x }
                    .onChanged { dragged = levels[level(at: $0.location.x)].id }
                    .onEnded {
                        let id = levels[level(at: $0.location.x)].id
                        if id != picked { pick(id) }
                        dragged = nil
                    }
            )
            .onChange(of: finger == nil) { _, isGone in if isGone { dragged = nil } }
            .padding(.horizontal, 4)
    }

    private var now: NightSpot? {
        guard !bar.isEmpty else { return nil }
        let middle = Self.knob / 2
        let x = at.map { level in finger.map { min(max($0, middle), bar.width - middle) } ?? place(level) }
        return NightSpot(bar: bar, knob: x.map { bar.minX + $0 }, lights: levels.map { EffortNight.light(of: $0.id) })
    }

    private var step: CGFloat { max(bar.width - Self.knob, 0) / CGFloat(max(levels.count - 1, 1)) }
    private func place(_ level: Int) -> CGFloat { Self.knob / 2 + step * CGFloat(level) }

    private func level(at x: CGFloat) -> Int {
        guard step > 0 else { return 0 }
        return min(max(Int(((x - Self.knob / 2) / step).rounded()), 0), levels.count - 1)
    }
}

private struct EffortBar: View {
    let spot: NightSpot
    /// In the bar's own points.
    let knob: CGFloat
    let part: CGFloat
    let night: CGFloat

    private static let size = NightSpot.knobSize

    var body: some View {
        let last = CGFloat(max(spot.lights.count - 1, 1))
        ZStack(alignment: .leading) {
            Capsule().fill(Color.page)
            Capsule().fill(Color(hex: 0x0f1013)).opacity(night)
            Capsule().fill(Color(hex: 0x4a4a4a)).frame(width: max(knob + Self.size / 2, 0)).opacity(spot.knob == nil ? 0 : 1 - night)
            ForEach(spot.lights.indices, id: \.self) { level in
                let at = CGFloat(level) / last
                Circle().fill(Color.text3).frame(width: 6, height: 6)
                    .offset(x: Self.size / 2 + (spot.bar.width - Self.size) * at - 3)
                    .opacity(1 - night * min(max((part - at) * 6 + 0.9, 0), 1))
            }
            ZStack {
                Circle().fill(Color.text1).shadow(color: .black.opacity(0.5), radius: 5, y: 3)
                Logo().fill(Color(hex: 0x16171a)).frame(width: 30, height: 30).opacity(night)
            }
            .frame(width: Self.size, height: Self.size)
            .offset(x: knob - Self.size / 2)
            .animation(.easeOut(duration: 0.2)) { $0.opacity(spot.knob == nil ? 0 : 1) }
        }
        .frame(width: spot.bar.width, height: 36, alignment: .leading)
    }
}
