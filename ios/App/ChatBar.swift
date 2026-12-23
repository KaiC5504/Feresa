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
    static let height: CGFloat = 40
    private static let size: CGFloat = 34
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
                        .type(14.5, .semibold)
                        .foregroundStyle(Color.text1)
                        .frame(width: Self.size, height: Self.size)
                        .glassEffect(.regular.interactive(), in: .circle)
                        // Small to look at, as large to touch as any other button.
                        .padding(5)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .padding(-5)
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
                if let mark { StatusMark(kind: mark, size: 15) }
                Text(title).type(15, .semibold).foregroundStyle(Color.text1).lineLimit(1)
                if open != nil {
                    Image(systemName: "chevron.down").type(9.5, .bold).foregroundStyle(Color.text3)
                }
            }
            .padding(.horizontal, 13)
            .frame(height: Self.size)
            .glassEffect(open == nil ? .regular : .regular.interactive(), in: .capsule)
            .padding(.vertical, 5)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.vertical, -5)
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
