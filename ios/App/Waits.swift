import FeresaLink
import SwiftUI

extension Ask {
    var isPlan: Bool { if case .plan = kind { true } else { false } }

    /// What it asks, in plain words.
    var wish: String {
        switch kind {
        case .permission(_, _, true, _, _): return "Wants to run a command"
        case .permission(let title, _, false, _, _):
            let verbs = ["Edit", "Write", "Read", "Run", "Search", "Fetch", "Open", "Create", "Delete", "Use", "Post"]
            guard let first = title.split(separator: " ").first, verbs.contains(String(first)) else { return title }
            return "Wants to \(title.prefix(1).lowercased() + title.dropFirst())"
        case .question: return "Has a question for you"
        case .plan: return "Has a plan for you to read"
        case .unknown: return "Needs an answer"
        }
    }

    /// The command, the file or the question itself.
    var matter: String? {
        switch kind {
        case .permission(_, let detail, _, _, _): detail
        case .question(let prompts, _): prompts.first?.question
        case .plan, .unknown: nil
        }
    }
}

extension Model {
    /// The owner has what this chat asks before their eyes.
    func sees(_ thread: String) -> Bool {
        switch path.last {
        case nil: place == .home
        case .chat(let shown): shown == thread && (inside[thread] ?? .chat) == .chat
        case .ask(let shown, _): shown == thread
        case .file, .newSession: false
        }
    }

    /// What comes up from below, over whatever else the owner does in the app.
    var asking: Ask? {
        waits.first { ask in
            if case .unknown = ask.kind { return false }
            return !later.contains(ask.itemId) && !unsent.contains(ask.itemId) && !sees(ask.threadId)
                && isCurrent(ask.threadId)
        }
    }

    func putOff(_ ask: Ask) { later.insert(ask.itemId) }
}

/// A session's name, what it wants and the command or question.
private struct WaitWords: View {
    let ask: Ask
    @Binding var open: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if ask.hasLead {
                let tint = ask.advice?.verdict.tint
                HeldLead(ask: ask)
                    .padding(.horizontal, tint == nil ? 0 : 14)
                    .padding(.vertical, tint == nil ? 0 : 12)
                    .background(tint ?? .clear, in: .rect(cornerRadius: 16, style: .continuous))
            }
            WaitName(ask: ask)
            WaitMatter(ask: ask, open: $open)
        }
    }
}

private struct WaitName: View {
    let ask: Ask
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(ask.sessionTitle).type(20, .semibold).tracking(-0.3).lineLimit(2)
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(ask.wish)
                if let session = model.home.sessions.first(where: { $0.sessionId == ask.sessionId }),
                   let device = model.unusualDevice(of: session) {
                    DeviceLabel(device: device).type(14).foregroundStyle(Color.text3)
                }
            }
            .type(16)
            .foregroundStyle(Color(hex: 0xc4c4c4))
            .padding(.top, 3)
        }
        .multilineTextAlignment(.leading)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct WaitMatter: View {
    let ask: Ask
    @Binding var open: Bool

    var body: some View {
        if let matter = ask.matter {
            // What is allowed here is never cut.
            if ask.hasOwnPage {
                Text(matter).type(17).lineLimit(4)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
            } else if ask.held != nil {
                HeldMatter(ask: ask, text: matter, open: $open)
            } else {
                CommandText(text: matter)
            }
        }
    }
}

/// What waits, as cards to swipe through.
struct WaitDeck: View {
    let asks: [Ask]
    @State private var at: String?

    var body: some View {
        if asks.count == 1 {
            WaitCard(ask: asks[0]).padding(.horizontal, 16)
        } else {
            VStack(spacing: 12) {
                ScrollView(.horizontal) {
                    HStack(alignment: .top, spacing: 10) {
                        ForEach(asks, id: \.itemId) { WaitCard(ask: $0).containerRelativeFrame(.horizontal) }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    .scrollTargetLayout()
                }
                .contentMargins(.horizontal, 16, for: .scrollContent)
                .scrollTargetBehavior(.viewAligned)
                .scrollPosition(id: $at)
                .scrollIndicators(.hidden)
                .scrollClipDisabled()
                HStack(spacing: 6) {
                    ForEach(asks, id: \.itemId) { ask in
                        let on = ask.itemId == (at ?? asks[0].itemId)
                        Capsule().fill(on ? Color(hex: 0xdddddd) : Color(hex: 0x555555)).frame(width: on ? 18 : 6, height: 6)
                    }
                }
                .animation(.glide, value: at)
                .accessibilityHidden(true)
            }
        }
    }
}

private struct WaitCard: View {
    let ask: Ask
    @Environment(Model.self) private var model
    @State private var isUnfolded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HeldTop(ask: ask, inset: 18, radius: 26)
            words.padding(18)
        }
        .frame(maxHeight: .infinity)
        .background {
            RoundedRectangle(cornerRadius: 26, style: .continuous)
                .fill(LinearGradient(
                    stops: [.init(color: Color(hex: 0x2b2a24), location: 0), .init(color: Color(hex: 0x222222), location: 0.6)],
                    startPoint: .topLeading, endPoint: .bottomTrailing))
                .shadow(color: .black.opacity(0.45), radius: 14, y: 12)
            RoundedRectangle(cornerRadius: 26, style: .continuous).strokeBorder(.white.opacity(0.1))
        }
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button(action: open) { WaitName(ask: ask) }
                .buttonStyle(SurfaceButton())
                .accessibilityHint("Opens the chat")
            // Not in the button, where a long command could not be scrolled.
            WaitMatter(ask: ask, open: $isUnfolded).padding(.top, 12).onTapGesture(perform: open)
            Spacer(minLength: 14)
            if case .permission = ask.kind {
                PermissionButtons(ask: ask, withSession: false)
            } else if ask.hasOwnPage {
                Button(ask.isPlan ? "Read the plan" : "Answer") {
                    model.path.append(.ask(thread: ask.threadId, item: ask.itemId))
                }
                .buttonStyle(WideButton(white: true))
            }
        }
    }

    private func open() { model.path.append(.chat(thread: ask.threadId)) }
}

/// What waits while the owner is anywhere else in the app. Not one of iOS's sheets, as those can't open over another.
struct WaitLayer: View {
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        let ask = model.asking
        ZStack(alignment: .bottom) {
            if let ask {
                Color.black.opacity(0.62).ignoresSafeArea()
                    .onTapGesture { model.putOff(ask) }
                    .accessibilityHidden(true)
                    .transition(.opacity)
                WaitSheet(ask: ask).id(ask.itemId)
                    .transition(still ? .opacity : .move(edge: .bottom).combined(with: .offset(y: 60)))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
        .animation(still ? .easeOut(duration: 0.2) : .spring(response: 0.4, dampingFraction: 0.84), value: ask?.itemId)
        .allowsHitTesting(ask != nil)
        .sensoryFeedback(.warning, trigger: ask?.itemId) { _, now in now != nil }
    }
}

private struct WaitSheet: View {
    let ask: Ask
    @Environment(Model.self) private var model
    @Environment(\.bar) private var bar
    @State private var pulled: CGFloat = 0
    /// It can come up under a finger that was about to press something else.
    @State private var ready = false
    /// Here, as the words are there twice, of which the ones that fit show.
    @State private var open = false

    var body: some View {
        VStack(spacing: 18) {
            Capsule().fill(Color(hex: 0x666666)).frame(width: 38, height: 5)
            ViewThatFits(in: .vertical) {
                WaitWords(ask: ask, open: $open)
                ScrollView { WaitWords(ask: ask, open: $open) }
            }
            buttons.allowsHitTesting(ready)
        }
        .padding(.init(top: 12, leading: 22, bottom: 24, trailing: 22))
        .background {
            RoundedRectangle(cornerRadius: 44, style: .continuous).fill(Color.composer)
            RoundedRectangle(cornerRadius: 44, style: .continuous).strokeBorder(.white.opacity(0.1))
        }
        .contentShape(.rect)
        .padding(.horizontal, 8)
        // Its round corners follow the screen's.
        .padding(.bottom, bar.edge < 0 ? -26 : 8)
        .padding(.top, 60)
        .offset(y: pulled)
        .gesture(
            DragGesture()
                .onChanged { pulled = max(0, $0.translation.height) }
                .onEnded { drag in
                    if drag.predictedEndTranslation.height > 140 { return model.putOff(ask) }
                    withAnimation(.pop) { pulled = 0 }
                })
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape) { model.putOff(ask) }
        .accessibilityIdentifier("waits")
        .task {
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            AccessibilityNotification.ScreenChanged().post()
            try? await Task.sleep(for: .milliseconds(450))
            ready = true
        }
    }

    @ViewBuilder private var buttons: some View {
        VStack(spacing: 10) {
            if ask.hasOwnPage {
                Button(ask.isPlan ? "Read the plan" : "Answer") {
                    model.putOff(ask)
                    model.path.append(.ask(thread: ask.threadId, item: ask.itemId))
                }
                .buttonStyle(WideButton(white: true))
                Button("Later") { model.putOff(ask) }.buttonStyle(WideButton())
            } else {
                PermissionButtons(ask: ask, withSession: false, stacked: true)
            }
        }
    }
}
