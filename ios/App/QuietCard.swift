import FeresaLink
import SwiftUI

/// The quiet sessions, folded by project. A row that is held is lifted and goes where the finger takes it, a session only
/// inside its project; Arrange shows a grip on each, which needs no holding.
struct QuietCard: View {
    let groups: [ProjectGroup]
    /// The projects whose sessions show, and those of which all do.
    @Binding var open: Set<String>
    @Binding var opened: Set<String>
    @Environment(Model.self) private var model
    @State private var arranging = false
    @State private var held: Held?
    @State private var frames = Frames()

    private nonisolated static let space = "quiet"
    /// Between the card's edge and the well of an open project.
    private static let gap: CGFloat = 8

    private enum Item: Hashable {
        case project(String)
        case session(String, of: String)
    }

    private struct Held: Equatable {
        let item: Item
        /// From the row's top to the finger.
        let grab: CGFloat
        /// The height of its list, which folds while the project is held.
        let list: CGFloat
        var finger: CGFloat
        var top: CGFloat
        var isDown = false
    }

    /// Where the rows are in the card. Nothing is drawn by it.
    private final class Frames {
        var rows: [Item: CGRect] = [:]
        var lists: [String: CGRect] = [:]
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 0) {
                GroupTitle(name: "Quiet")
                Spacer(minLength: 0)
                if arranging || groups.count > 1 || groups.contains(where: { $0.sessions.count > 1 }) { button }
            }
            VStack(spacing: 0) {
                ForEach(groups) { group in
                    VStack(spacing: 0) {
                        line(group)
                        if open.contains(group.id), held?.item != .project(group.id) { list(group).transition(.opacity) }
                    }
                }
            }
            .overlay(alignment: .top) { lifted }
            .coordinateSpace(.named(Self.space))
            .listCard()
            if arranging, !model.quietOrder.isEmpty {
                Button("Back to newest first") { withAnimation(.glide) { model.quietOrder = QuietOrder() } }
                    .buttonStyle(QuietButton())
                    .padding(.top, 6)
                    .transition(.opacity)
            }
        }
        // With the page any shorter, iOS would pull it from under the finger.
        .padding(.bottom, held?.list ?? 0)
        .sensoryFeedback(.impact(weight: .medium), trigger: held?.item) { _, now in now != nil }
        .sensoryFeedback(.selection, trigger: model.quietOrder) { _, _ in held != nil }
        .onChange(of: items) { if let held, !items.contains(held.item) { self.held = nil } }
        // The grip goes with these, and iOS may not say that its drag is over.
        .onChange(of: arranging) { held = nil }
        .onChange(of: model.place) { (arranging, held) = (false, nil) }
    }

    private var items: [Item] {
        groups.flatMap { group in [.project(group.id)] + group.sessions.map { .session($0.sessionId, of: group.id) } }
    }

    private var button: some View {
        Button { withAnimation(.glide) { arranging.toggle() } } label: {
            Text(arranging ? "Done" : "Arrange")
                .type(14.5, .semibold)
                .foregroundStyle(arranging ? Color.well : .text2)
                .padding(.horizontal, 14)
                .frame(minHeight: 32)
                .background(arranging ? Color.text1 : .clear, in: .capsule)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.trailing, 16)
        .accessibilityHint(arranging ? "" : "Puts projects and sessions in your own order")
    }

    private func line(_ group: ProjectGroup) -> some View {
        let isOpen = open.contains(group.id)
        return Button {
            if held == nil { withAnimation(.glide) { if isOpen { open.remove(group.id) } else { open.insert(group.id) } } }
        } label: {
            ProjectLine(group: group, isOpen: isOpen, hasLine: !isOpen && isAfterClosed(group), isArranging: arranging)
        }
        .buttonStyle(SurfaceButton())
        .accessibilityValue(isOpen ? "Open" : "Closed")
        .modifier(row(.project(group.id)))
    }

    /// The well of an open project is line enough.
    private func isAfterClosed(_ group: ProjectGroup) -> Bool {
        guard let at = groups.firstIndex(where: { $0.id == group.id }), at > 0 else { return false }
        return !open.contains(groups[at - 1].id)
    }

    private func list(_ group: ProjectGroup) -> some View {
        let all = Binding { opened.contains(group.id) } set: { if $0 { opened.insert(group.id) } else { opened.remove(group.id) } }
        return SessionList(sessions: group.sessions, of: group.name, inset: SessionRow.inWell, isOpen: all) { session, isFirst in
            SessionRow(
                session: session, device: model.unusualDevice(of: session), isFirst: isFirst, namesProject: false, isArranging: arranging)
                .modifier(row(.session(session.sessionId, of: group.id)))
        }
        .background(Color(hex: 0x161616))
        .clipShape(.rect(cornerRadius: 17, style: .continuous))
        .padding(.init(top: 0, leading: Self.gap, bottom: Self.gap, trailing: Self.gap))
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(Self.space)) } action: { frames.lists[group.id] = $0 }
        .onDisappear { frames.lists[group.id] = nil }
    }

    private func row(_ item: Item) -> ArrangedRow {
        ArrangedRow(
            space: Self.space, isHeld: held?.item == item, isArranging: arranging,
            placed: { frames.rows[item] = $0 }, gone: { gone(item) },
            hasRoom: { hasRoom(item, $0, past: $1) }, lift: { lift(item, $0) }, step: { step(item, by: $0) })
    }

    /// The held row itself, over the gap it left. The card's edge would cut off what goes past it.
    @ViewBuilder private var lifted: some View {
        if let held {
            let isSession = if case .session = held.item { true } else { false }
            Group {
                switch held.item {
                case .project(let id):
                    if let group = groups.first(where: { $0.id == id }) {
                        ProjectLine(group: group, isOpen: false, hasLine: false, isArranging: true)
                    }
                case .session(let id, let project):
                    if let session = groups.first(where: { $0.id == project })?.sessions.first(where: { $0.sessionId == id }) {
                        SessionRow(
                            session: session, device: model.unusualDevice(of: session), isFirst: true, namesProject: false, isArranging: true)
                    }
                }
            }
            .overlay(alignment: .trailing) { Grip() }
            .background {
                RoundedRectangle(cornerRadius: 18, style: .continuous).fill(Color.button)
                    .padding(.horizontal, isSession ? 0 : 5)
                    .padding(.vertical, 2)
                    .shadow(color: .black.opacity(held.isDown ? 0 : 0.45), radius: 10, y: 4)
            }
            .padding(.horizontal, isSession ? Self.gap : 0)
            .offset(y: held.top)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }

    // MARK: Moving

    private func lift(_ item: Item, _ move: HoldToDrag.Move) {
        switch move {
        case .began(let y):
            guard let frame = frames.rows[item] else { return }
            var list: CGFloat = 0
            if case .project(let id) = item, open.contains(id) { list = frames.lists[id]?.height ?? 0 }
            withAnimation(.glide) { held = Held(item: item, grab: y - frame.minY, list: list, finger: y, top: frame.minY) }
        case .moved(let y): follow(item, to: y)
        case .scrolled(let by): if let held { follow(item, to: held.finger + by) }
        case .ended: putDown(item)
        }
    }

    private func gone(_ item: Item) {
        frames.rows[item] = nil
        if held?.item == item { held = nil }
    }

    /// Also until the row itself is in sight, which in its last place may be under the bar.
    private func hasRoom(_ item: Item, _ way: HoldToDrag.Way, past edge: CGFloat) -> Bool {
        guard let held, held.item == item, !held.isDown, let among = rows(of: item) else { return false }
        let top = held.top - among.start
        switch way {
        case .up: return top > among.rows.kept(-.infinity) || held.top < held.finger + edge
        case .down:
            let end = held.top + (frames.rows[item]?.height ?? 0)
            return top < among.rows.kept(.infinity) || end > held.finger - edge
        }
    }

    private func follow(_ item: Item, to y: CGFloat) {
        guard var now = held, now.item == item, !now.isDown, let among = rows(of: item) else { return }
        var rows = among.rows
        let top = rows.kept(y - now.grab - among.start)
        rows.move(to: top)
        (now.finger, now.top) = (y, among.start + top)
        held = now
        if rows.order != among.rows.order { withAnimation(.glide) { put(rows.order, of: item) } }
    }

    private func putDown(_ item: Item) {
        guard held?.item == item, held?.isDown == false else { return }
        let slot = rows(of: item).map { $0.start + $0.rows.slot }
        withAnimation(.timingCurve(0.22, 1, 0.36, 1, duration: 0.25)) {
            held?.isDown = true
            if let slot { held?.top = slot }
        } completion: {
            // Another may have been lifted meanwhile.
            guard held?.item == item, held?.isDown == true else { return }
            withAnimation(.glide) { held = nil }
        }
    }

    /// The rows it moves among, and where they start in the card. A drag keeps the view it began with, `groups` too, so
    /// their order is asked of the model.
    private func rows(of item: Item) -> (rows: LiftedRows, start: CGFloat)? {
        switch item {
        case .project(let id):
            var heights: [String: CGFloat] = [:]
            for group in groups {
                let list = open.contains(group.id) && group.id != id ? frames.lists[group.id]?.height ?? 0 : 0
                heights[group.id] = (frames.rows[.project(group.id)]?.height ?? 0) + list
            }
            return (LiftedRows(order: QuietOrder.arranged(groups.map(\.id), by: model.quietOrder.projects), heights: heights, held: id), 0)
        case .session(let id, let project):
            guard let group = groups.first(where: { $0.id == project }), let list = frames.lists[project] else { return nil }
            var heights: [String: CGFloat] = [:]
            for session in group.sessions { heights[session.sessionId] = frames.rows[.session(session.sessionId, of: project)]?.height }
            // Those behind "Show more" have no row.
            let shown = QuietOrder.arranged(group.sessions.map(\.sessionId), by: model.quietOrder.sessions[project] ?? [])
                .filter { heights[$0] != nil }
            return (LiftedRows(order: shown, heights: heights, held: id), list.minY)
        }
    }

    private func put(_ order: [String], of item: Item) {
        switch item {
        case .project: model.quietOrder.put(projects: order)
        case .session(_, let project):
            let shown = Set(order)
            let own = model.home.sessions.filter { $0.project == project }
            let quiet = Set(own.filter { $0.group == .quiet }.map(\.sessionId))
            let all = groups.first { $0.id == project }?.sessions.map(\.sessionId) ?? []
            let rest = QuietOrder.arranged(all, by: model.quietOrder.sessions[project] ?? [])
                .filter { quiet.contains($0) && !shown.contains($0) }
            model.quietOrder.put(sessions: order + rest, of: project, all: Set(own.map(\.sessionId)))
        }
    }

    private func step(_ item: Item, by step: Int) {
        guard let rows = rows(of: item)?.rows, let at = rows.order.firstIndex(of: rows.held),
              rows.order.indices.contains(at + step) else { return }
        var order = rows.order
        order.swapAt(at, at + step)
        withAnimation(.glide) { put(order, of: item) }
    }
}

/// The one line that the quiet sessions of a project fold into.
private struct ProjectLine: View {
    let group: ProjectGroup
    let isOpen: Bool
    let hasLine: Bool
    var isArranging = false
    @Environment(Model.self) private var model

    var body: some View {
        HStack(spacing: 14) {
            Group {
                if group.id.isEmpty {
                    Icon(.folder, size: 20)
                } else {
                    ProjectFace(project: group.name, icon: group.icon.flatMap { model.icons.here.contains($0) ? $0 : nil }, size: 30)
                }
            }
            .frame(width: 34)
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(group.name).type(17, .semibold).foregroundStyle(Color.text1).lineLimit(1)
                Text("\(group.sessions.count)").type(14).foregroundStyle(Color.text3).contentTransition(.numericText())
            }
            Spacer(minLength: 0)
            if !isArranging { Icon(.chevron, size: 18).foregroundStyle(Color.text3).rotationEffect(.degrees(isOpen ? 90 : 0)) }
        }
        .foregroundStyle(Color.text2)
        .padding(.vertical, 11)
        .padding(.leading, 16)
        .padding(.trailing, isArranging ? Grip.width : 16)
        .frame(minHeight: 54)
        .overlay(alignment: .top) {
            if hasLine { Rectangle().fill(Color.hair).frame(height: 1).padding(.leading, SessionRow.text) }
        }
    }
}

private struct ArrangedRow: ViewModifier {
    let space: String
    let isHeld: Bool
    let isArranging: Bool
    let placed: (CGRect) -> Void
    let gone: () -> Void
    let hasRoom: (HoldToDrag.Way, CGFloat) -> Bool
    let lift: (HoldToDrag.Move) -> Void
    let step: (Int) -> Void

    func body(content: Content) -> some View {
        content
            // Letting go is no tap.
            .disabled(isHeld)
            .gesture(HoldToDrag(after: 0.35, space: space, hasRoom: hasRoom, move: lift))
            .overlay(alignment: .trailing) {
                if isArranging { Grip().gesture(HoldToDrag(after: 0, space: space, hasRoom: hasRoom, move: lift)).transition(.opacity) }
            }
            .opacity(isHeld ? 0 : 1)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(space)) } action: { placed($0) }
            .onDisappear(perform: gone)
            .accessibilityAction(named: "Move up") { step(-1) }
            .accessibilityAction(named: "Move down") { step(1) }
    }
}

struct Grip: View {
    static let width: CGFloat = 54

    var body: some View {
        Icon(.grip, size: 20)
            .foregroundStyle(Color.text3)
            .frame(width: Self.width)
            .frame(maxHeight: .infinity)
            .contentShape(.rect)
            .accessibilityHidden(true)
    }
}

/// UIKit's own long press: one in SwiftUI would hold up the scrolling of the list it is in.
struct HoldToDrag: UIGestureRecognizerRepresentable {
    enum Move {
        case began(CGFloat), moved(CGFloat)
        /// The list went on under a finger at its edge.
        case scrolled(CGFloat)
        case ended
    }

    enum Way { case up, down }

    let after: TimeInterval
    let space: String
    /// Whether the list may go on that way, with the finger that far past where its edge begins.
    let hasRoom: (Way, CGFloat) -> Bool
    let move: (Move) -> Void

    func makeCoordinator(converter: CoordinateSpaceConverter) -> EdgeScroll { EdgeScroll() }

    func makeUIGestureRecognizer(context: Context) -> UILongPressGestureRecognizer {
        let press = UILongPressGestureRecognizer()
        press.minimumPressDuration = after
        press.delegate = context.coordinator
        return press
    }

    func handleUIGestureRecognizerAction(_ press: UILongPressGestureRecognizer, context: Context) {
        let y = context.converter.location(in: .named(space)).y
        switch press.state {
        case .began:
            move(.began(y))
            context.coordinator.start(with: press, hasRoom: hasRoom) { move(.scrolled($0)) }
        case .changed: move(.moved(y))
        case .ended, .cancelled, .failed:
            context.coordinator.stop()
            move(.ended)
        default: break
        }
    }
}

/// Scrolls a list while a finger that holds one of its rows is near its top or end.
final class EdgeScroll: NSObject, UIGestureRecognizerDelegate {
    private weak var press: UIGestureRecognizer?
    private weak var list: UIScrollView?
    private var hasRoom: (HoldToDrag.Way, CGFloat) -> Bool = { _, _ in false }
    private var moved: (CGFloat) -> Void = { _ in }
    private var began: CGFloat = 0
    private var link: CADisplayLink?
    /// The bar lies over the list's end.
    private static let (top, end): (CGFloat, CGFloat) = (60, 150)
    private static let fastest: CGFloat = 600

    func start(with press: UIGestureRecognizer, hasRoom: @escaping (HoldToDrag.Way, CGFloat) -> Bool, moved: @escaping (CGFloat) -> Void) {
        stop()
        guard let window = press.view?.window else { return }
        var at = window.hitTest(press.location(in: window), with: nil)
        while let view = at, !(view is UIScrollView) { at = view.superview }
        (self.press, list, self.hasRoom, self.moved) = (press, at as? UIScrollView, hasRoom, moved)
        began = press.location(in: window).y
        link = CADisplayLink(target: self, selector: #selector(tick))
        link?.add(to: .main, forMode: .common)
    }

    /// A row is a button, which has the touch first and would keep the hold from ever beginning.
    func gestureRecognizer(_ press: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        !(other is UIPanGestureRecognizer)
    }

    func stop() {
        link?.invalidate()
        link = nil
    }

    @objc private func tick(_ link: CADisplayLink) {
        guard let press, let list, press.state == .began || press.state == .changed else { return stop() }
        let y = press.location(in: list).y - list.bounds.minY
        let above = Self.top - y, below = y - (list.bounds.height - Self.end)
        let part = above > 0 ? -min(above / Self.top, 1) : below > 0 ? min(below / Self.end, 1) : 0
        // A row can be held right at an edge without being dragged there.
        let dragged = press.location(in: nil).y - began
        guard part != 0, abs(dragged) > 10, (dragged > 0) == (part > 0), part > 0 ? hasRoom(.down, below) : hasRoom(.up, above) else { return }
        let inset = list.adjustedContentInset
        let most = max(-inset.top, list.contentSize.height + inset.bottom - list.bounds.height)
        let to = min(max(list.contentOffset.y + part * Self.fastest * link.duration, -inset.top), most)
        let by = to - list.contentOffset.y
        // A list pulled past its end springs back by itself.
        guard by != 0, (by > 0) == (part > 0) else { return }
        list.contentOffset.y = to
        moved(by)
    }
}
