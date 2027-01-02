import FeresaLink
import SwiftUI

/// One session, with the bar of its places.
struct SessionScreen: View {
    let thread: String
    @Environment(Model.self) private var model
    @Environment(\.bar) private var outer
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var folded = false
    @State private var typing = false
    @State private var sheet = false
    /// A press on Chat while it shows.
    @State private var toNewest = 0

    private static let items: [BarItem<SessionPlace>] = [
        .init(id: .chat, icon: .chat, title: "Chat"), .init(id: .browser, icon: .globe, title: "Browser"),
        .init(id: .terminal, icon: .terminal, title: "Terminal"), .init(id: .changes, icon: .file, title: "Changes"),
    ]
    private var place: SessionPlace { model.inside[thread] ?? .chat }

    var body: some View {
        let place = place
        ZStack {
            Color.page.ignoresSafeArea()
            // Behind another place it has no say in that one's bar.
            ChatScreen(
                thread: thread, shown: place == .chat, barFolded: place == .chat ? $folded : .constant(folded), toEndAsked: toNewest)
                .underTitle()
                // Kept, so that it stands where it was left.
                .opacity(place == .chat ? 1 : 0)
                .allowsHitTesting(place == .chat)
                .accessibilityHidden(place != .chat)
            Group {
                switch place {
                case .chat: EmptyView()
                // The page itself goes up to the screen's edge.
                case .browser: BrowserPlace(thread: thread, barFolded: $folded)
                case .terminal: TerminalPlace(thread: thread, barFolded: $folded).underTitle()
                case .changes: ChangesPlace(thread: thread, barFolded: $folded).underTitle()
                }
            }
            .transition(.opacity)
        }
        .overlay(alignment: .top) {
            if place != .browser { SessionTitle(thread: thread) { sheet = true }.transition(.opacity) }
        }
        .overlay {
            PlaceBar(
                items: Self.items, current: place, folded: folded, overPage: place == .browser,
                unfold: { move { folded = false } }, pick: pick
            )
            .padding(.horizontal, 16)
            .padding(.bottom, outer.edge)
            .opacity(typing ? 0 : 1)
            .accessibilityHidden(typing)
            .frame(maxHeight: .infinity, alignment: .bottom)
            .ignoresSafeArea(.keyboard)
        }
        .environment(\.bar, Bar(folded: folded, covered: typing, edge: outer.edge))
        .swipesBack()
        .sheet(isPresented: $sheet) { ChatSheet(thread: thread) }
        // It would stand over the cover, and over what waits.
        .onChange(of: model.lock.covers || model.asking != nil) { _, covered in if covered { sheet = false } }
        // The browser's address stands beside the round button from the start.
        .onChange(of: place, initial: true) { _, now in folded = now == .browser }
        .knowsKeyboard($typing)
        #if DEBUG
        .onAppear { sheet = DemoScreen.asked == .sheet }
        .task {
            // A chat that comes to its place unfolds the bar.
            for _ in 0..<12 where DemoScreen.asked == .folded {
                folded = true
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
        #endif
    }

    private func pick(_ new: SessionPlace) {
        if new == place {
            if new == .chat { toNewest += 1 }
        } else {
            move {
                model.inside[thread] = new
                folded = new == .browser
            }
        }
    }

    private func move(_ change: () -> Void) { withAnimation(still ? nil : .glide, change) }
}

private struct SessionTitle: View {
    let thread: String
    let open: () -> Void
    @Environment(Model.self) private var model

    var body: some View {
        let page = model.chat(thread)
        ChatBar(
            title: page?.title ?? "", project: model.place(page?.project ?? "", of: thread), mark: page.map { model.kind($0.mark, of: thread) },
            open: page?.about == nil ? nil : open)
    }
}

private extension View {
    /// Leaves the title its place at the top.
    func underTitle() -> some View {
        safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: ChatBar.height) }
    }
}
