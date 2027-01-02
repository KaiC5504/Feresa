import FeresaLink
import SwiftUI

/// A command, path or tool name in full. A long one scrolls by itself, so the buttons under it stay near.
struct CommandText: View {
    let text: String
    @State private var thumb: Thumb?

    var body: some View {
        AtMost(height: 240) {
            // A short one in a scroll view would keep drags on it from the page.
            ViewThatFits(in: .vertical) {
                words
                ScrollView { words }
                    .scrollBounceBehavior(.basedOnSize)
                    .scrollIndicators(.hidden)
                    .onScrollGeometryChange(for: Thumb?.self) { Thumb($0) } action: { _, now in thumb = now }
                    .onDisappear { thumb = nil }
                    .accessibilityIdentifier("command")
            }
        }
        // iOS's own goes after a moment, and nobody should allow a command without seeing that it goes on.
        .overlay(alignment: .topTrailing) {
            if let thumb {
                Capsule().fill(Color.text3)
                    .frame(width: 3, height: thumb.height)
                    .padding(.trailing, 4)
                    .offset(y: thumb.top)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
        }
        .background(Color.well)
        .clipShape(.rect(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.hair).allowsHitTesting(false))
    }

    private var words: some View {
        Text(text)
            .type(14, .regular, .monospaced)
            .foregroundStyle(Color(hex: 0xdddddd))
            .textSelection(.enabled)
            // With large text the room can come out a line short, and the end of what is allowed would be cut.
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
    }
}

/// Where the mark at the side of a scrolled text stands; none when all of it shows.
private struct Thumb: Equatable {
    private static let margin: CGFloat = 8
    let top: CGFloat
    let height: CGFloat

    init?(_ now: ScrollGeometry) {
        let (whole, shown) = (now.contentSize.height, now.containerSize.height)
        guard shown > 0, whole > shown + 1 else { return nil }
        let track = shown - 2 * Self.margin
        height = max(28, track * shown / whole)
        let gone = min(max(now.contentOffset.y / (whole - shown), 0), 1)
        top = Self.margin + (track - height) * gone
    }
}

/// As high as what is in it, up to a height.
private struct AtMost: Layout {
    let height: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let whole = subviews[0].sizeThatFits(.init(width: proposal.width, height: nil))
        return CGSize(width: whole.width, height: min(whole.height, height))
    }

    func placeSubviews(in room: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews[0].place(at: room.origin, proposal: .init(room.size))
    }
}

struct PermissionButtons: View {
    let ask: Ask
    let withSession: Bool
    /// One over the other, Allow first.
    var stacked = false
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            UnsentLine(ask: ask)
            if let answer = model.answering[ask.itemId] {
                AskOutcome(answer == .deny ? "Denying…" : "Allowing…").frame(maxWidth: .infinity, minHeight: stacked ? 114 : 52)
            } else {
                if stacked {
                    VStack(spacing: 10) {
                        allow
                        deny
                    }
                } else {
                    Uneven { deny; allow }
                }
                if withSession {
                    Button("Allow for this session") { send(.allowForSession) }.buttonStyle(QuietButton())
                }
            }
        }
        .disabled(model.isAway(ask.threadId))
    }

    private var deny: some View {
        Button("Deny") { send(.deny) }.buttonStyle(WideButton(white: ask.isAdvisedAgainst))
    }
    private var allow: some View {
        Button(withSession || ask.held != nil ? "Allow once" : "Allow") { send(.allow) }
            .buttonStyle(WideButton(white: !ask.isAdvisedAgainst))
    }

    private func send(_ answer: Answer) { Task { await model.answer(ask, answer) } }
}

/// Two buttons in a row, the second one wider.
struct Uneven: Layout {
    private let gap: CGFloat = 10
    private let share: CGFloat = 1 / 2.6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 300
        return CGSize(width: width, height: zip(subviews, widths(width)).map { $0.sizeThatFits(.init(width: $1, height: nil)).height }.max() ?? 0)
    }

    func placeSubviews(in room: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = room.minX
        for (view, width) in zip(subviews, widths(room.width)) {
            view.place(at: CGPoint(x: x, y: room.minY), proposal: .init(width: width, height: room.height))
            x += width + gap
        }
    }

    private func widths(_ width: CGFloat) -> [CGFloat] {
        let first = (width - gap) * share
        return [first, width - gap - first]
    }
}

/// Why an answer is not there; nothing when none is missing.
struct UnsentLine: View {
    let item: String
    let thread: String
    @Environment(Model.self) private var model

    init(item: String, thread: String) { (self.item, self.thread) = (item, thread) }
    init(ask: Ask) { self.init(item: ask.itemId, thread: ask.threadId) }

    var body: some View {
        if let words {
            Text(words)
                .type(14.5)
                .foregroundStyle(Color.failed)
                .padding(.bottom, 4)
        }
    }

    private var words: String? {
        let pc = model.pc(of: thread)
        if model.unsent.contains(item) { return "Your answer has not reached \(pc). It goes again by itself." }
        return model.refusals[item].map { "\(pc.leading) did not take your answer. \($0)" }
    }
}

struct AskOutcome: View {
    let words: String
    init(_ words: String) { self.words = words }

    var body: some View {
        Text(words).type(15.5, .medium).foregroundStyle(Color.text2)
    }
}

/// What waits, or waited, as a card in the chat and on its own page.
struct AskCard: View {
    let ask: Ask
    @Environment(Model.self) private var model
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HeldTop(ask: ask, inset: 16, radius: 20)
            matter.padding(16)
        }
        .surface(line: .hair2)
    }

    private var matter: some View {
        VStack(alignment: .leading, spacing: 0) {
            switch ask.kind {
            case .permission(let title, let detail, _, let canAllowForSession, let held):
                heading(title)
                if let detail, held != nil {
                    HeldMatter(ask: ask, text: detail, open: $open).padding(.top, ask.advice == nil ? 12 : 4)
                } else if let detail {
                    CommandText(text: detail).padding(.top, 12)
                }
                if ask.state == .pending {
                    PermissionButtons(ask: ask, withSession: canAllowForSession).padding(.top, 14)
                } else {
                    AskOutcome(outcome).padding(.top, 12)
                }
            case .question(let prompts, let answers): QuestionForm(ask: ask, prompts: prompts, given: answers)
            case .plan(let markdown): PlanForm(ask: ask, markdown: markdown)
            case .unknown:
                heading("Needs an answer")
                Text("\(model.pc(of: ask.threadId).leading) runs a newer Feresa. Answer this one there, or update the app.")
                    .foregroundStyle(Color.text2)
                    .padding(.top, 8)
            }
        }
    }

    private func heading(_ text: String) -> some View {
        HStack(spacing: 10) {
            if ask.state == .pending { StatusMark(kind: .needsYou) }
            Text(text).type(17, .semibold)
        }
    }

    private var outcome: String {
        switch ask.state {
        case .pending: ""
        case .allowed: "Allowed once"
        case .allowedForSession: "Allowed for this session"
        case .denied: "Denied"
        case .expired: "No longer needed"
        }
    }
}

private struct QuestionForm: View {
    let ask: Ask
    let prompts: [Prompt]
    let given: [[String]]?
    @Environment(Model.self) private var model
    private var picked: [Int: [String]] { model.drafts[ask.itemId]?.picked ?? [:] }
    private var typed: [Int: String] { model.drafts[ask.itemId]?.typed ?? [:] }

    private var open: Bool { ask.state == .pending && model.answering[ask.itemId] == nil }
    /// The question that shows while they are answered one by one.
    private var at: Int { min(model.drafts[ask.itemId]?.at ?? 0, prompts.count - 1) }
    @State private var forward = true
    @State private var movingOn: Task<Void, Never>?
    @Environment(\.accessibilityReduceMotion) private var still

    private var answers: [[String]] {
        prompts.indices.map { i in
            let own = (typed[i] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return prompts[i].options.map(\.label).filter { picked[i]?.contains($0) == true } + (own.isEmpty ? [] : [own])
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 22) {
            if open, prompts.count > 1 {
                ZStack(alignment: .topLeading) {
                    prompt(at).id(at).transition(
                        .asymmetric(
                            insertion: still ? .opacity : .offset(x: forward ? 36 : -36).combined(with: .opacity),
                            removal: .identity))
                }
            } else {
                ForEach(prompts.indices, id: \.self) { i in prompt(i) }
            }
            if open {
                VStack(alignment: .leading, spacing: 6) {
                    UnsentLine(ask: ask)
                    HStack(spacing: 10) {
                        if at > 0 { Button("Back") { go(to: at - 1) }.buttonStyle(WideButton()) }
                        if at < prompts.count - 1 {
                            Button("Next") { go(to: at + 1) }
                                .buttonStyle(WideButton(white: true))
                                .disabled(answers[at].isEmpty)
                        } else {
                            Button(prompts.count > 1 ? "Send answers" : "Send answer") {
                                Task { await model.answer(ask, .question(answers: answers)) }
                            }
                            .buttonStyle(WideButton(white: true))
                            .disabled(model.isAway(ask.threadId) || answers.contains(where: \.isEmpty))
                        }
                    }
                }
            } else {
                AskOutcome(
                    ask.state == .pending ? "Sending…" : ask.state == .expired ? "No longer needed" : "Answered")
            }
        }
    }

    private func prompt(_ i: Int) -> some View {
        let prompt = prompts[i]
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 9) {
                if open { StatusMark(kind: .needsYou, size: 16) }
                SectionTitle(text: prompts.count > 1 ? "Question \(i + 1) of \(prompts.count)" : "Question")
            }
            Text(prompt.question).type(17, .semibold)
            if prompt.multiSelect, open {
                Text("Pick any that fit").type(14).foregroundStyle(Color.text3)
            }
            ForEach(prompt.options, id: \.label) { option in
                Button { pick(option.label, in: i) } label: { OptionLabel(option: option, on: isOn(option.label, in: i)) }
                    .buttonStyle(SurfaceButton())
                    .disabled(!open)
                    .accessibilityAddTraits(isOn(option.label, in: i) ? .isSelected : [])
            }
            if open {
                Field(prompt: "Type your answer", text: Binding { typed[i] ?? "" } set: { type($0, in: i) })
            } else if let own = own(i) {
                Text(own).foregroundStyle(Color.text1)
            }
        }
    }

    private func isOn(_ label: String, in i: Int) -> Bool {
        if let given, given.indices.contains(i) { return given[i].contains(label) }
        return picked[i]?.contains(label) == true
    }

    private func own(_ i: Int) -> String? {
        guard let given, given.indices.contains(i) else { return nil }
        let labels = prompts[i].options.map(\.label)
        let own = given[i].filter { !labels.contains($0) }
        return own.isEmpty ? nil : own.joined(separator: "\n")
    }

    private func pick(_ label: String, in i: Int) {
        let now = picked[i] ?? []
        let next = now.contains(label) ? now.filter { $0 != label } : prompts[i].multiSelect ? now + [label] : [label]
        model.drafts[ask.itemId, default: .init()].picked[i] = next
        movingOn?.cancel()
        if prompts[i].multiSelect || next.isEmpty { return }
        model.drafts[ask.itemId]?.typed[i] = nil
        if i == prompts.count - 1 { return }
        movingOn = Task {
            // Long enough to see what was picked.
            try? await Task.sleep(for: .milliseconds(260))
            if !Task.isCancelled { go(to: i + 1) }
        }
    }

    private func type(_ text: String, in i: Int) {
        movingOn?.cancel()
        model.drafts[ask.itemId, default: .init()].typed[i] = text
        // One answer to a question that takes one.
        if !prompts[i].multiSelect, !text.isEmpty { model.drafts[ask.itemId]?.picked[i] = nil }
    }

    private func go(to i: Int) {
        movingOn?.cancel()
        forward = i > at
        withAnimation(.glide) { model.drafts[ask.itemId, default: .init()].at = i }
    }
}

private struct OptionLabel: View {
    let option: PromptOption
    let on: Bool

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(option.label).type(16, .medium)
                if !option.description.isEmpty {
                    Text(option.description).type(14).foregroundStyle(Color.text2)
                }
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            Icon(.check, size: 18).opacity(on ? 1 : 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 11)
        .background(on ? Color.button : .raised, in: .rect(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(on ? Color.white.opacity(0.4) : Color.hair))
    }
}

struct Field: View {
    let prompt: String
    @Binding var text: String

    var body: some View {
        TextField(prompt, text: $text, prompt: Text(prompt).foregroundStyle(Color.text3), axis: .vertical)
            .lineLimit(1...8)
            .accessibilityLabel(prompt)
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .background(Color.composer, in: .rect(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color.hair2))
            .keepsKeyboard()
    }
}

private struct PlanForm: View {
    let ask: Ask
    let markdown: String
    @Environment(Model.self) private var model
    private var feedback: String { model.drafts[ask.itemId]?.feedback ?? "" }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 9) {
                if ask.state == .pending { StatusMark(kind: .needsYou, size: 16) }
                SectionTitle(text: "Plan")
            }
            MarkdownText(text: markdown)
            if ask.state != .pending {
                AskOutcome(
                    ask.state == .denied ? "Kept planning" : ask.state == .expired ? "No longer needed" : "Approved")
            } else if let answer = model.answering[ask.itemId] {
                AskOutcome(answer == .plan(approve: true, feedback: nil) ? "Approving…" : "Sending…")
            } else {
                Field(prompt: "What should change?", text: Binding { feedback } set: { model.drafts[ask.itemId, default: .init()].feedback = $0 })
                VStack(alignment: .leading, spacing: 6) {
                    UnsentLine(ask: ask)
                    HStack(spacing: 10) {
                        Button("Keep planning") {
                            let words = feedback.trimmingCharacters(in: .whitespacesAndNewlines)
                            send(.plan(approve: false, feedback: words.isEmpty ? nil : words))
                        }
                        .buttonStyle(WideButton())
                        Button("Approve") { send(.plan(approve: true, feedback: nil)) }
                            .buttonStyle(WideButton(white: true))
                    }
                }
                .disabled(model.isAway(ask.threadId))
            }
        }
    }

    private func send(_ answer: Answer) { Task { await model.answer(ask, answer) } }
}

/// A question or a plan with the whole page to itself.
struct AskPage: View {
    let thread: String
    let item: String
    @Environment(Model.self) private var model
    @State private var trouble: String?

    var body: some View {
        ScrollView {
            if let ask = model.ask(thread: thread, item: item) {
                VStack(spacing: 10) {
                    AskCard(ask: ask)
                    Button("Open the chat") { model.path.append(.chat(thread: thread)) }.buttonStyle(QuietButton())
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
            } else {
                Text(trouble ?? (model.isAway(thread) ? "Can't reach \(model.pc(of: thread))" : "Opening…"))
                    .foregroundStyle(Color.text2)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 180)
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Color.page)
        .fadesUnderTitle()
        .chatBar(
            title: model.ask(thread: thread, item: item)?.sessionTitle ?? "",
            project: model.place(model.ask(thread: thread, item: item)?.project ?? "", of: thread), mark: nil)
        .task(id: model.device(of: thread)?.id) { trouble = await model.open(thread) }
        .onDisappear { model.close(thread) }
    }
}

extension Ask {
    var hasOwnPage: Bool {
        switch kind {
        case .question, .plan: true
        case .permission, .unknown: false
        }
    }
}
