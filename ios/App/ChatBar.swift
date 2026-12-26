import SwiftUI
import UIKit

extension View {
    /// The title over a chat, and the way back.
    func chatBar(title: String, project: String, mark: StatusMark.Kind?, open: (() -> Void)? = nil) -> some View {
        safeAreaInset(edge: .top, spacing: 0) { ChatBar(title: title, project: project, mark: mark, open: open) }
            .background(SwipeBack())
            .toolbarVisibility(.hidden, for: .navigationBar)
    }
}

struct ChatBar: View {
    static let height: CGFloat = 44
    private static let size: CGFloat = 38
    let title: String
    let project: String
    let mark: StatusMark.Kind?
    let open: (() -> Void)?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ZStack {
            HStack {
                Button { dismiss() } label: {
                    Image(systemName: "chevron.left")
                        .type(16, .semibold)
                        .foregroundStyle(Color.text1)
                        .frame(width: Self.size, height: Self.size)
                        .glassEffect(.regular.interactive(), in: .circle)
                        // Small to look at, as large to touch as any other button.
                        .padding(4)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .padding(-4)
                .accessibilityLabel("Back")
                Spacer()
            }
            if !title.isEmpty {
                pill.padding(.horizontal, Self.size + 10)
            }
        }
        .padding(.horizontal, 16)
        .frame(height: Self.height)
    }

    private var pill: some View {
        Button { open?() } label: {
            HStack(spacing: 7) {
                if let mark { StatusMark(kind: mark, size: 16.5) }
                Text(title).type(16, .semibold).foregroundStyle(Color.text1).lineLimit(1)
                if open != nil {
                    Image(systemName: "chevron.down").type(10.5, .bold).foregroundStyle(Color.text3)
                }
            }
            .padding(.horizontal, 15)
            .frame(height: Self.size)
            .glassEffect(open == nil ? .regular : .regular.interactive(), in: .capsule)
            .padding(.vertical, 4)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.vertical, -4)
        .allowsHitTesting(open != nil)
        .accessibilityElement(children: .combine)
        .accessibilityValue(project)
        .accessibilityAddTraits(open == nil ? .isHeader : [.isHeader, .isButton])
        .accessibilityHint(open == nil ? "" : "Steps, changed files and settings")
    }
}

/// UIKit turns the swipe from the left edge off along with its own bar.
private struct SwipeBack: UIViewControllerRepresentable {
    func makeUIViewController(context: Context) -> Holder { Holder() }
    func updateUIViewController(_ holder: Holder, context: Context) {}

    final class Holder: UIViewController {
        override func viewWillAppear(_ animated: Bool) {
            super.viewWillAppear(animated)
            allow()
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            // Only by now is a page with an identity of its own among the others.
            allow()
        }

        private func allow() {
            guard let pages = navigationController, let swipe = pages.interactivePopGestureRecognizer else { return }
            Rule.shared.pages = pages
            swipe.delegate = Rule.shared
            swipe.isEnabled = true
        }
    }

    /// Outlives the chat: a swipe that begins with no page to go back to would leave Home stuck.
    final class Rule: NSObject, UIGestureRecognizerDelegate {
        static let shared = Rule()
        weak var pages: UINavigationController?

        func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
            (pages?.viewControllers.count ?? 0) > 1 && pages?.transitionCoordinator == nil
        }
    }
}

extension View {
    /// Text that scrolls up melts into the page behind the title, and is gone before the clock.
    func fadesUnderTitle() -> some View {
        scrollEdgeEffectHidden(true, for: .top)
            .overlay(alignment: .top) {
                Color.clear.frame(height: 10)
                    .background {
                        VStack(spacing: 0) {
                            Color.page
                            LinearGradient(
                                stops: [.init(color: .page, location: 0), .init(color: .page.opacity(0.86), location: 0.5),
                                        .init(color: .page.opacity(0), location: 1)],
                                startPoint: .top, endPoint: .bottom)
                                .frame(height: ChatBar.height + 10)
                        }
                        .ignoresSafeArea(edges: .top)
                    }
                    .allowsHitTesting(false)
            }
    }
}
