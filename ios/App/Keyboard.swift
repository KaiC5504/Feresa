import SwiftUI
import UIKit

extension View {
    /// While this is written in, a tap anywhere else on the page puts the keyboard away.
    func closesKeyboardOutside() -> some View { background(OutsideTaps().accessibilityHidden(true)) }
}

/// UIKit's, as a tap SwiftUI looks for over the whole page would not reach the title or a button.
private struct OutsideTaps: UIViewRepresentable {
    func makeUIView(context: Context) -> Place { Place() }
    func updateUIView(_ place: Place, context: Context) {}

    final class Place: UIView, UIGestureRecognizerDelegate {
        private lazy var tap: UITapGestureRecognizer = {
            let tap = UITapGestureRecognizer(target: self, action: #selector(close))
            // What is tapped still does what it does.
            tap.cancelsTouchesInView = false
            tap.delegate = self
            return tap
        }()

        init() {
            super.init(frame: .zero)
            isUserInteractionEnabled = false
        }

        required init?(coder: NSCoder) { fatalError() }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            tap.view?.removeGestureRecognizer(tap)
            if window != nil { page?.addGestureRecognizer(tap) }
        }

        /// Not the window: menus are in it too, and a tap in one is not outside.
        private var page: UIView? {
            var last: UIViewController?
            for responder in sequence(first: self as UIResponder, next: \.next) {
                if let controller = responder as? UIViewController { last = controller }
            }
            return last?.view
        }

        @objc private func close() { window?.endEditing(true) }

        func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            if bounds.contains(touch.location(in: self)) { return false }
            // Another field takes the keyboard over by itself.
            return !sequence(first: touch.view, next: { $0?.superview }).contains { $0 is any UITextInput }
        }

        func gestureRecognizer(
            _ gesture: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
        ) -> Bool { true }
    }
}
