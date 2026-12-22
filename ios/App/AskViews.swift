import FeresaLink
import SwiftUI

/// A command, path or tool name in full.
struct CommandText: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.system(size: 14, design: .monospaced))
            .foregroundStyle(Color(hex: 0xdddddd))
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(Color.well, in: .rect(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.hair))
    }
}

struct PermissionButtons: View {
    let ask: Ask
    let withSession: Bool
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if model.unsent.contains(ask.itemId) { UnsentLine() }
            if let answer = model.answering[ask.itemId] {
                AskOutcome(answer == .deny ? "Denying…" : "Allowing…").frame(minHeight: 48)
            } else {
                HStack(spacing: 10) {
                    Button("Deny") { send(.deny) }.buttonStyle(PillButton())
                    Button("Allow once") { send(.allow) }.buttonStyle(PillButton(main: true))
                }
                if withSession {
                    Button("Allow for this session") { send(.allowForSession) }.buttonStyle(QuietButton())
                }
            }
        }
        .disabled(model.away)
    }

    private func send(_ answer: Answer) { Task { await model.answer(ask, answer) } }
}

struct UnsentLine: View {
    var body: some View {
        Text("Your answer has not reached your PC. It goes again by itself.")
            .font(.system(size: 14.5))
            .foregroundStyle(Color.failed)
            .padding(.bottom, 4)
    }
}

struct AskOutcome: View {
    let words: String
    init(_ words: String) { self.words = words }

    var body: some View {
        Text(words).font(.system(size: 15.5, weight: .medium)).foregroundStyle(Color.text2)
    }
}

/// What waits, or waited, as a card in the chat and on its own page.
struct AskCard: View {
    let ask: Ask

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            switch ask.kind {
            case .permission(let title, let detail, let canAllowForSession):
                heading(title)
                if let detail { CommandText(text: detail).padding(.top, 12) }
                if ask.state == .pending {
                    PermissionButtons(ask: ask, withSession: canAllowForSession).padding(.top, 14)
                } else {
                    AskOutcome(outcome).padding(.top, 12)
                }
            case .question(let prompts, let answers): QuestionForm(ask: ask, prompts: prompts, given: answers)
            case .plan(let markdown): PlanForm(ask: ask, markdown: markdown)
            case .unknown:
                heading("Needs an answer")
                Text("Your PC runs a newer Feresa. Answer this one there, or update the app.")
                    .foregroundStyle(Color.text2)
                    .padding(.top, 8)
            }
        }
        .padding(16)
        .surface(line: .hair2)
    }

    private func heading(_ text: String) -> some View {
        HStack(spacing: 10) {
            if ask.state == .pending { StatusMark(kind: .needsYou) }
            Text(text).font(.system(size: 17, weight: .semibold))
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
    @State private var picked: [Int: [String]] = [:]
    @State private var typed: [Int: String] = [:]

    private var open: Bool { ask.state == .pending && model.answering[ask.itemId] == nil }

    private var answers: [[String]] {
        prompts.indices.map { i in
            let own = (typed[i] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return prompts[i].options.map(\.label).filter { picked[i]?.contains($0) == true } + (own.isEmpty ? [] : [own])
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 22) {
            ForEach(prompts.indices, id: \.self) { i in prompt(i) }
            if open {
                VStack(alignment: .leading, spacing: 6) {
                    if model.unsent.contains(ask.itemId) { UnsentLine() }
                    Button(prompts.count > 1 ? "Send answers" : "Send answer") {
                        Task { await model.answer(ask, .question(answers: answers)) }
                    }
                    .buttonStyle(PillButton(main: true))
                    .disabled(model.away || answers.contains(where: \.isEmpty))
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
            Text(prompt.question).font(.system(size: 17, weight: .semibold))
            if prompt.multiSelect, open {
                Text("Pick any that fit").font(.system(size: 14)).foregroundStyle(Color.text3)
            }
            ForEach(prompt.options, id: \.label) { option in
                Button { pick(option.label, in: i) } label: { OptionLabel(option: option, on: isOn(option.label, in: i)) }
                    .buttonStyle(SurfaceButton())
                    .disabled(!open)
                    .accessibilityAddTraits(isOn(option.label, in: i) ? .isSelected : [])
            }
            if open {
                Field(prompt: "Type your answer", text: Binding { typed[i] ?? "" } set: { typed[i] = $0 })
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
        if now.contains(label) {
            picked[i] = now.filter { $0 != label }
        } else {
            picked[i] = prompts[i].multiSelect ? now + [label] : [label]
        }
    }
}

private struct OptionLabel: View {
    let option: PromptOption
    let on: Bool

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(option.label).font(.system(size: 16, weight: .medium))
                if !option.description.isEmpty {
                    Text(option.description).font(.system(size: 14)).foregroundStyle(Color.text2)
                }
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "checkmark").font(.system(size: 14, weight: .semibold)).opacity(on ? 1 : 0)
                .accessibilityHidden(true)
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
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .background(Color.composer, in: .rect(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color.hair2))
    }
}

private struct PlanForm: View {
    let ask: Ask
    let markdown: String
    @Environment(Model.self) private var model
    @State private var feedback = ""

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
                Field(prompt: "What should change?", text: $feedback)
                VStack(alignment: .leading, spacing: 6) {
                    if model.unsent.contains(ask.itemId) { UnsentLine() }
                    HStack(spacing: 10) {
                        Button("Keep planning") {
                            let words = feedback.trimmingCharacters(in: .whitespacesAndNewlines)
                            send(.plan(approve: false, feedback: words.isEmpty ? nil : words))
                        }
                        .buttonStyle(PillButton())
                        Button("Approve") { send(.plan(approve: true, feedback: nil)) }
                            .buttonStyle(PillButton(main: true))
                    }
                }
                .disabled(model.away)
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
                Text(trouble ?? (model.away ? "Can't reach your PC" : "Opening…"))
                    .foregroundStyle(Color.text2)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 180)
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Color.page)
        .chatBar(
            title: model.ask(thread: thread, item: item)?.sessionTitle ?? "",
            project: model.ask(thread: thread, item: item)?.project ?? "", mark: nil)
        .task { trouble = await model.open(thread) }
        .onDisappear { model.close(thread) }
    }
}
