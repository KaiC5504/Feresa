import FeresaLink
import SwiftUI
import UIKit

/// A page's picture, under the finger: a tap and a drag go to the page, two fingers make the picture larger here.
struct PageCanvas: UIViewRepresentable {
    let live: PageLive
    let shown: PagePhoto?
    let pointer: PagePoint?
    /// Claude has it: touches do nothing but say so.
    let blocked: Bool
    let canBack: Bool
    let canForward: Bool
    let name: String
    let act: (PageAct) -> Void
    let nudge: () -> Void

    func makeUIView(context: Context) -> PageView { PageView() }

    func updateUIView(_ view: PageView, context: Context) {
        (view.act, view.nudge) = (act, nudge)
        (view.blocked, view.canBack, view.canForward) = (blocked, canBack, canForward)
        view.accessibilityLabel = name.isEmpty ? "The page" : "The page \(name), as a picture"
        live.scrolled = { [weak view] in view?.confirm($0) }
        view.show(shown)
        view.point(at: pointer)
    }
}

final class PageView: UIView, UIGestureRecognizerDelegate {
    var act: (PageAct) -> Void = { _ in }
    var nudge: () -> Void = {}
    var blocked = false { didSet { if blocked { glide.stop() } } }
    var canBack = false
    var canForward = false

    private let content = UIView()
    private let picture = UIImageView()
    private let pointer = PointerView()
    private let turn = TurnBubble()
    private let pan = UIPanGestureRecognizer()
    private let fromLeft = UIScreenEdgePanGestureRecognizer()
    private let fromRight = UIScreenEdgePanGestureRecognizer()
    private let glide = Glide()

    private var shown: PagePhoto?
    private var pointed: PagePoint?
    private var zoom: CGFloat = 1
    /// How far the enlarged picture is pushed out at its top left.
    private var offset = CGPoint.zero
    /// How far the page went under the finger beyond what the picture shows, and what of it the PC has yet to hear.
    private var ahead: CGFloat = 0
    private var unheard: CGFloat = 0
    private var settle: Task<Void, Never>?
    private var last = CGPoint.zero
    private var sideways = false

    init() {
        super.init(frame: .zero)
        clipsToBounds = true
        isAccessibilityElement = true
        accessibilityTraits = .image
        for view in [content, picture, pointer] { view.layer.anchorPoint = .zero }
        content.addSubview(picture)
        content.addSubview(pointer)
        addSubview(content)
        addSubview(turn)
        pointer.isHidden = true

        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(pinched))
        pan.addTarget(self, action: #selector(dragged))
        pan.maximumNumberOfTouches = 1
        (fromLeft.edges, fromRight.edges) = (.left, .right)
        for edge in [fromLeft, fromRight] {
            edge.addTarget(self, action: #selector(turned))
            pan.require(toFail: edge)
        }
        for gesture in [tap, pinch, pan, fromLeft, fromRight] {
            gesture.delegate = self
            addGestureRecognizer(gesture)
        }
        glide.moved = { [weak self] in self?.move(by: $0, at: self?.last ?? .zero) }
    }

    required init?(coder: NSCoder) { fatalError() }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            glide.stop()
            settle?.cancel()
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        place()
    }

    // MARK: The picture

    /// Points of the phone for one of the page's.
    private var fit: CGFloat {
        guard let width = shown?.size.width, width > 0 else { return 1 }
        return bounds.width / width
    }

    func show(_ photo: PagePhoto?) {
        guard photo?.number != shown?.number else { return }
        if photo?.page != shown?.page {
            glide.stop()
            (zoom, offset, unheard) = (1, .zero, 0)
        }
        shown = photo
        picture.image = photo?.image
        // The rest of what was dragged is in a later picture.
        ahead = unheard
        place()
    }

    private func place() {
        guard let shown else { return }
        let size = CGSize(width: shown.size.width * fit, height: shown.size.height * fit)
        offset.x = min(max(offset.x, 0), max(size.width * zoom - bounds.width, 0))
        offset.y = min(max(offset.y, 0), max(size.height * zoom - bounds.height, 0))
        backgroundColor = ahead > 0 ? shown.top : shown.bottom
        content.transform = .identity
        content.bounds.size = size
        content.center = CGPoint(x: -offset.x, y: -offset.y)
        content.transform = CGAffineTransform(scaleX: zoom, y: zoom)
        picture.bounds.size = size
        picture.center = CGPoint(x: 0, y: ahead * fit)
        // The pointer stays as large as it is, however large the picture.
        pointer.transform = CGAffineTransform(scaleX: 1 / zoom, y: 1 / zoom)
    }

    func point(at point: PagePoint?) {
        guard point != pointed else { return }
        let appears = pointed == nil
        pointed = point
        guard let point else {
            UIView.animate(withDuration: 0.2) { self.pointer.alpha = 0 }
            return
        }
        let place = CGPoint(x: CGFloat(point.x) * fit, y: CGFloat(point.y) * fit)
        pointer.isHidden = false
        if appears || UIAccessibility.isReduceMotionEnabled {
            pointer.center = place
            UIView.animate(withDuration: 0.2) { self.pointer.alpha = 1 }
        } else {
            let curve = UICubicTimingParameters(controlPoint1: CGPoint(x: 0.22, y: 1), controlPoint2: CGPoint(x: 0.36, y: 1))
            let motion = UIViewPropertyAnimator(duration: 0.45, timingParameters: curve)
            motion.addAnimations { self.pointer.center = place }
            motion.startAnimation()
        }
    }

    private func onPage(_ at: CGPoint) -> CGPoint {
        CGPoint(x: (at.x + offset.x) / zoom / fit, y: (at.y + offset.y) / zoom / fit)
    }

    // MARK: Touches

    @objc private func tapped(_ gesture: UITapGestureRecognizer) {
        guard shown != nil else { return }
        if blocked { return nudge() }
        let at = gesture.location(in: self)
        ripple(at: at)
        let point = onPage(at)
        act(.tap(x: Float(point.x), y: Float(point.y - ahead)))
    }

    private func ripple(at point: CGPoint) {
        let ring = UIView(frame: CGRect(x: point.x - 22, y: point.y - 22, width: 44, height: 44))
        ring.isUserInteractionEnabled = false
        ring.layer.cornerRadius = 22
        ring.backgroundColor = UIColor(white: 0.5, alpha: 0.35)
        ring.layer.borderColor = UIColor(white: 1, alpha: 0.5).cgColor
        ring.layer.borderWidth = 1
        addSubview(ring)
        if !UIAccessibility.isReduceMotionEnabled { ring.transform = CGAffineTransform(scaleX: 0.35, y: 0.35) }
        UIView.animate(withDuration: 0.38, delay: 0, options: .curveEaseOut) {
            ring.transform = .identity
            ring.alpha = 0
        } completion: { _ in
            ring.removeFromSuperview()
        }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        glide.stop()
        super.touchesBegan(touches, with: event)
    }

    @objc private func dragged(_ gesture: UIPanGestureRecognizer) {
        let at = gesture.location(in: self)
        switch gesture.state {
        case .began:
            glide.stop()
            let way = gesture.velocity(in: self)
            sideways = abs(way.x) > abs(way.y)
            if blocked, zoom == 1 { nudge() }
            last = at
        case .changed:
            let by = gesture.translation(in: self)
            gesture.setTranslation(.zero, in: self)
            last = at
            move(by: by, at: at)
        case .ended:
            let speed = gesture.velocity(in: self)
            glide.start(zoom > 1 ? speed : sideways ? CGPoint(x: speed.x, y: 0) : CGPoint(x: 0, y: speed.y))
        default: break
        }
    }

    /// An enlarged picture goes first, and the page takes what is left at its edge.
    private func move(by: CGPoint, at: CGPoint) {
        guard let shown else { return }
        var left = by
        if zoom > 1 {
            let room = CGSize(
                width: max(shown.size.width * fit * zoom - bounds.width, 0),
                height: max(shown.size.height * fit * zoom - bounds.height, 0))
            let next = CGPoint(x: min(max(offset.x - by.x, 0), room.width), y: min(max(offset.y - by.y, 0), room.height))
            left = CGPoint(x: by.x - (offset.x - next.x), y: by.y - (offset.y - next.y))
            offset = next
        }
        if sideways { left.y = 0 } else { left.x = 0 }
        if !blocked, left != .zero {
            let (dx, dy) = (left.x / fit / zoom, left.y / fit / zoom)
            ahead = min(max(ahead + dy, -shown.size.height), shown.size.height)
            unheard += dy
            let point = onPage(at)
            act(.scroll(x: Float(point.x), y: Float(point.y), dx: Float(dx), dy: Float(dy)))
        }
        place()
    }

    /// The PC has scrolled by this much. At the end of a page nothing moves and no picture comes, so ours goes back.
    func confirm(_ dy: CGFloat) {
        unheard -= dy
        if abs(unheard) < 0.5 { unheard = 0 }
        settle?.cancel()
        settle = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(600))
            guard let self, !Task.isCancelled, unheard == 0, ahead != 0 else { return }
            ahead = 0
            UIView.animate(withDuration: 0.25, delay: 0, options: [.curveEaseOut, .allowUserInteraction]) { self.place() }
        }
    }

    @objc private func pinched(_ gesture: UIPinchGestureRecognizer) {
        guard gesture.state == .changed, shown != nil else { return }
        glide.stop()
        let next = min(max(zoom * gesture.scale, 1), 4)
        gesture.scale = 1
        let at = gesture.location(in: self)
        offset = CGPoint(x: (offset.x + at.x) * next / zoom - at.x, y: (offset.y + at.y) * next / zoom - at.y)
        zoom = next < 1.02 ? 1 : next
        place()
    }

    @objc private func turned(_ gesture: UIScreenEdgePanGestureRecognizer) {
        let back = gesture === fromLeft
        let far = gesture.translation(in: self).x * (back ? 1 : -1)
        switch gesture.state {
        case .began, .changed: turn.pull(far, back: back, at: gesture.location(in: self).y, in: bounds)
        case .ended:
            if turn.isReady { act(back ? .back : .forward) }
            turn.leave(back: back, in: bounds)
        default: turn.leave(back: back, in: bounds)
        }
    }

    override func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        if gesture === fromLeft { return canBack && !blocked }
        if gesture === fromRight { return canForward && !blocked }
        if gesture === pan, !canBack, pan.location(in: self).x < 28 {
            // The app's own way back.
            let way = pan.velocity(in: self)
            return way.x < abs(way.y)
        }
        return true
    }

    func gestureRecognizer(
        _ gesture: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
    ) -> Bool {
        // iOS goes back to the page before from anywhere on this one, which is the page's own to drag.
        guard let view = other.view, !view.isDescendant(of: self) else { return false }
        return other is UIPanGestureRecognizer && (gesture === pan || gesture === fromLeft || gesture === fromRight)
    }
}

/// Goes on by itself after the finger let go, as fast as iOS's own lists do.
private final class Glide: NSObject {
    var moved: (CGPoint) -> Void = { _ in }
    private var speed = CGPoint.zero
    private var link: CADisplayLink?

    func start(_ speed: CGPoint) {
        guard max(abs(speed.x), abs(speed.y)) > 60 else { return }
        self.speed = speed
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    func stop() {
        link?.invalidate()
        link = nil
    }

    @objc private func tick(_ link: CADisplayLink) {
        let time = link.targetTimestamp - link.timestamp
        moved(CGPoint(x: speed.x * time, y: speed.y * time))
        let slower = pow(0.998, time * 1000)
        speed = CGPoint(x: speed.x * slower, y: speed.y * slower)
        if max(abs(speed.x), abs(speed.y)) < 12 { stop() }
    }
}

/// The arrow that comes in from the edge when a swipe goes to the page before or after.
private final class TurnBubble: UIView {
    private static let side: CGFloat = 46
    private static let enough: CGFloat = 84
    private let arrow = CAShapeLayer()
    private(set) var isReady = false

    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: Self.side, height: Self.side))
        isUserInteractionEnabled = false
        alpha = 0
        backgroundColor = UIColor(Color.button)
        layer.cornerRadius = Self.side / 2
        arrow.fillColor = nil
        arrow.strokeColor = UIColor(Color.text1).cgColor
        arrow.lineWidth = 2.2
        arrow.lineCap = .round
        arrow.lineJoin = .round
        layer.addSublayer(arrow)
    }

    required init?(coder: NSCoder) { fatalError() }

    func pull(_ far: CGFloat, back: Bool, at y: CGFloat, in room: CGRect) {
        if alpha == 0 {
            let inset = CGAffineTransform(translationX: (Self.side - 24) / 2, y: (Self.side - 24) / 2)
            arrow.path = Path(outline: (back ? IconName.back : .forward).outline).applying(inset).cgPath
            center.y = min(max(y, Self.side), max(room.height - Self.side, Self.side))
            alpha = 1
        }
        let part = min(max(far / Self.enough, 0), 1)
        let x = -Self.side / 2 + part * (Self.side + 12)
        center.x = back ? x : room.width - x
        let ready = part == 1
        if ready != isReady {
            isReady = ready
            if ready { UIImpactFeedbackGenerator(style: .light).impactOccurred() }
            backgroundColor = UIColor(ready ? Color.text1 : .button)
            arrow.strokeColor = UIColor(ready ? Color.page : .text1).cgColor
        }
    }

    func leave(back: Bool, in room: CGRect) {
        UIView.animate(withDuration: 0.18, delay: 0, options: .curveEaseIn) {
            self.center.x = back ? -Self.side / 2 : room.width + Self.side / 2
        } completion: { _ in
            self.alpha = 0
            self.isReady = false
            self.backgroundColor = UIColor(Color.button)
            self.arrow.strokeColor = UIColor(Color.text1).cgColor
        }
    }
}

/// Claude's pointer, its tip at the view's own corner.
private final class PointerView: UIView {
    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: 30, height: 30))
        isUserInteractionEnabled = false
        let arrow = CAShapeLayer()
        // The drawing's tip is at 5, 5 of its 24.
        let scale = 30.0 / 24
        let fit = CGAffineTransform(scaleX: scale, y: scale).translatedBy(x: -5, y: -5)
        arrow.path = Path(outline: IconName.pick.outline).applying(fit).cgPath
        arrow.fillColor = UIColor(Color.claude).cgColor
        arrow.strokeColor = UIColor.white.cgColor
        arrow.lineWidth = 1.6
        arrow.lineJoin = .round
        arrow.shadowOpacity = 0.35
        arrow.shadowRadius = 4
        arrow.shadowOffset = CGSize(width: 0, height: 2)
        layer.addSublayer(arrow)
    }

    required init?(coder: NSCoder) { fatalError() }
}

extension Color {
    /// Where Claude is at work itself.
    static let claude = Color(hex: 0xd97757)
}
