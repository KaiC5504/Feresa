import SwiftUI
import UIKit

extension View {
    /// A tap here leaves the keyboard up; one anywhere else on the page puts it away.
    func keepsKeyboard() -> some View { background(OutsideTaps()) }
}

/// UIKit's, as a tap SwiftUI looks for over the whole page would not reach the title or a button.
private struct OutsideTaps: UIViewRepresentable {
    func makeUIView(context: Context) -> Place { Place() }
    func updateUIView(_ place: Place, context: Context) {}

    final class Place: UIView, UIGestureRecognizerDelegate {
        /// A page can have several, each with a recognizer of its own, and all must agree on what is outside.
        private static let all = NSHashTable<Place>.weakObjects()
        private weak var page: UIView?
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
            Self.all.add(self)
        }

        required init?(coder: NSCoder) { fatalError() }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            tap.view?.removeGestureRecognizer(tap)
            page = window == nil ? nil : wholePage
            page?.addGestureRecognizer(tap)
        }

        /// Not the window: menus are in it too, and a tap in one is not outside.
        private var wholePage: UIView? {
            var last: UIView?
            for responder in sequence(first: self as UIResponder, next: \.next) {
                // From a sheet it goes on to the page behind it.
                if let view = (responder as? UIViewController)?.view, isDescendant(of: view) { last = view }
            }
            return last
        }

        @objc private func close() { window?.endEditing(true) }

        func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            let places = Self.all.allObjects.filter { $0.window != nil && $0.page === page }
            if places.contains(where: { $0.bounds.contains(touch.location(in: $0)) }) { return false }
            // Another field takes the keyboard over by itself.
            return !sequence(first: touch.view, next: { $0?.superview }).contains { $0 is any UITextInput }
        }

        func gestureRecognizer(
            _ gesture: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
        ) -> Bool { true }
    }
}
