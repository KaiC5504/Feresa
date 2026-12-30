import FeresaLink
import SwiftUI

/// What stands behind a chat's title: its steps, what runs, and how it goes on.
struct ChatSheet: View {
    let thread: String
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    private var page: ChatPage? { model.chat(thread) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    if let about = page?.about { sections(about) }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
            .background(Color.surface)
            .safeAreaInset(edge: .bottom) {
                if page?.about?.canStop == true { StopButton(thread: thread) }
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    VStack(alignment: .leading, spacing: 0) {
                        Text(page?.title ?? "").type(17, .semibold)
                        Text(page?.project ?? "").type(13.5).foregroundStyle(Color.text3)
                    }
                    .lineLimit(1)
                    .frame(maxWidth: 270, alignment: .leading)
                    .fixedSize()
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isHeader)
                }
                .sharedBackgroundVisibility(.hidden)
                ToolbarItem(placement: .topBarTrailing) {
                    Button { dismiss() } label: { Icon(.close, size: 23, label: "Close") }
                }
            }
        }
        .tint(Color.text1)
        .foregroundStyle(Color.text1)
        .presentationBackground(Color.surface)
        .presentationDragIndicator(.visible)
    }

    @ViewBuilder private func sections(_ about: About) -> some View {
        if !about.plan.isEmpty { PlanSection(steps: about.plan) }
        if !about.tasks.isEmpty { RunningSection(tasks: about.tasks) }
        if !about.models.isEmpty || !about.modes.isEmpty { SettingsSection(thread: thread, about: about) }
        if about.context != nil || !about.limits.isEmpty { UsageSection(about: about) }
        if about.chats.count > 1 { chats(about.chats) }
    }

    private func chats(_ chats: [ChatLink]) -> some View {
        SheetSection(title: "Chats in this session", detail: "") {
            ForEach(chats, id: \.threadId) { chat in
                Button {
                    dismiss()
                    if chat.threadId != thread { model.path.append(.chat(thread: chat.threadId)) }
                } label: {
                    HStack(spacing: 12) {
                        StatusMark(kind: chat.mark.kind)
                        Text(chat.title).type(16).lineLimit(1)
                        Spacer(minLength: 0)
                        if chat.threadId == thread { Text("This one").type(14).foregroundStyle(Color.text3) }
                    }
                    .frame(minHeight: 48)
                }
                .buttonStyle(SurfaceButton())
            }
        }
    }
}

private struct SheetSection<Content: View>: View {
    let title: String
    let detail: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                SectionTitle(text: title)
                Spacer()
                Text(detail).type(14).monospacedDigit().foregroundStyle(Color.text3)
            }
            .padding(.horizontal, 4)
            VStack(alignment: .leading, spacing: 0) { content }
                .padding(.horizontal, 14)
                .padding(.vertical, 4)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.raised.opacity(0.55), in: .rect(cornerRadius: 18, style: .continuous))
        }
    }
}

private struct StopButton: View {
    let thread: String
    @Environment(Model.self) private var model
    @State private var stopping = false

    var body: some View {
        VStack(spacing: 6) {
            if let trouble = model.chatTrouble[thread] {
                Text(trouble).type(14.5).foregroundStyle(Color.failed)
            }
            Button(stopping ? "Stopping…" : "Stop") {
                stopping = true
                Task {
                    await model.stop(thread)
                    stopping = false
                }
            }
            .buttonStyle(PillButton())
            .disabled(stopping || model.isAway(thread))
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(Color.surface)
    }
}

// MARK: Steps

/// The steps as a constellation: the done ones lit and joined, the current one a star.
private struct PlanSection: View {
    let steps: [PlanStep]
    /// Where each step's star sits across the sky, as in the PC's panel.
    private static let sky: [CGFloat] = [9, 25, 14, 30, 12, 24, 8]

    var body: some View {
        SheetSection(title: "Progress", detail: "\(steps.count { $0.state == .done }) of \(steps.count)") {
            ForEach(Array(steps.enumerated()), id: \.offset) { i, step in
                Text(step.text)
                    .type(15.5, step.state == .working ? .medium : .regular)
                    .foregroundStyle(step.state == .working ? Color.text1 : step.state == .done ? .text2 : .text3)
                    .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
                    .padding(.vertical, 3)
                    .padding(.leading, 50)
                    .background { sky(i) }
                    .accessibilityElement(children: .combine)
                    .accessibilityValue(value(step.state))
            }
        }
    }

    private func value(_ state: PlanState) -> String {
        switch state {
        case .done: "Done"
        case .working: "Working on it"
        case .pending: "Not started"
        }
    }

    private func place(_ i: Int) -> CGFloat { Self.sky[i % Self.sky.count] }

    /// Half of each line to a neighbour is in this row, half in that one's.
    private func sky(_ i: Int) -> some View {
        GeometryReader { room in
            let middle = room.size.height / 2
            if i > 0 {
                line(from: CGPoint(x: (place(i - 1) + place(i)) / 2, y: 0), to: CGPoint(x: place(i), y: middle),
                     lit: joined(i - 1))
            }
            if i < steps.count - 1 {
                line(from: CGPoint(x: place(i), y: middle),
                     to: CGPoint(x: (place(i) + place(i + 1)) / 2, y: room.size.height), lit: joined(i))
            }
            mark(steps[i].state).position(x: place(i), y: middle)
        }
    }

    private func joined(_ i: Int) -> Bool { steps[i].state == .done && steps[i + 1].state != .pending }

    private func line(from: CGPoint, to: CGPoint, lit: Bool) -> some View {
        Path { path in
            path.move(to: from)
            path.addLine(to: to)
        }
        .stroke(.white.opacity(lit ? 0.45 : 0.12), lineWidth: 1)
    }

    @ViewBuilder private func mark(_ state: PlanState) -> some View {
        switch state {
        case .working: StatusMark(kind: .running, size: 18)
        case .done, .pending:
            Circle().fill(state == .done ? Color.white : Color(hex: 0x5c5c5c)).frame(width: 5, height: 5)
                .background { Circle().fill(.white.opacity(state == .done ? 0.14 : 0)).frame(width: 13, height: 13) }
        }
    }
}

// MARK: Running

private struct RunningSection: View {
    let tasks: [RunningTask]

    private static let kinds: [(TaskKind, IconName)] = [
        (.agent, .agents), (.command, .terminal), (.monitor, .eye), (.workflow, .flow), (.other, .tool),
    ]

    var body: some View {
        SheetSection(title: "Running", detail: "\(tasks.count)") {
            TimelineView(.periodic(from: .now, by: 1)) { now in
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Self.kinds, id: \.0) { kind, icon in
                        ForEach(tasks.filter { $0.kind == kind }, id: \.id) { task in
                            HStack(spacing: 11) {
                                Icon(icon, size: 19).foregroundStyle(Color.text3).frame(width: 20)
                                Text(task.name).type(15.5).lineLimit(1)
                                Spacer(minLength: 0)
                                Text(elapsed(now.date.timeIntervalSince1970 - Double(task.startedMs) / 1000))
                                    .type(14)
                                    .monospacedDigit()
                                    .foregroundStyle(Color.text3)
                                    .fixedSize()
                            }
                            .frame(minHeight: 42)
                            .accessibilityElement(children: .combine)
                        }
                    }
                }
            }
        }
    }

    private func elapsed(_ time: TimeInterval) -> String {
        let seconds = max(0, Int(time))
        if seconds < 60 { return "\(seconds)s" }
        if seconds < 3600 { return "\(seconds / 60)m \(seconds % 60)s" }
        return "\(seconds / 3600)h \(seconds / 60 % 60)m"
    }
}

// MARK: Model, mode and use

private struct SettingsSection: View {
    let thread: String
    let about: About
    @Environment(Model.self) private var model

    var body: some View {
        SheetSection(title: "How it works", detail: "") {
            if !about.models.isEmpty {
                PickRow(
                    title: "Model", choices: about.models.map { Choice(id: $0.id, label: $0.label) }, picked: about.model
                ) { model.pickModel($0, of: about, in: thread) }
            }
            if !about.efforts.isEmpty {
                PickRow(title: "Effort", choices: about.efforts, picked: about.effort) {
                    model.pickEffort($0, of: about, in: thread)
                }
            }
            if !about.modes.isEmpty {
                PickRow(title: "Mode", choices: about.modes, picked: about.mode) { id in
                    Task { await model.act(thread) { try await $0.setMode(threadId: thread, mode: id) } }
                }
            }
            if !about.canStop, let trouble = model.chatTrouble[thread] {
                Text(trouble).type(14.5).foregroundStyle(Color.failed).padding(.vertical, 8)
            }
        }
        .disabled(model.isAway(thread))
    }
}

private extension About {
    var efforts: [Choice] { models.first { $0.id == model }?.efforts ?? [] }
}

private extension Model {
    func pickModel(_ id: String, of about: About, in thread: String) {
        let takes = about.models.first { $0.id == id }?.efforts ?? []
        let effort = takes.contains { $0.id == about.effort } ? about.effort : nil
        Task { await act(thread) { try await $0.setModel(threadId: thread, model: id, effort: effort) } }
    }

    func pickEffort(_ id: String, of about: About, in thread: String) {
        guard let now = about.model else { return }
        Task { await act(thread) { try await $0.setModel(threadId: thread, model: now, effort: id) } }
    }
}

/// The model and its effort, in the message box.
struct ModelChip: View {
    let thread: String
    let about: About
    @Environment(Model.self) private var model

    var body: some View {
        if let now = about.models.first(where: { $0.id == about.model }) {
            Menu {
                MenuPicks(
                    title: "Model", choices: about.models.map { Choice(id: $0.id, label: $0.label) }, picked: about.model
                ) { model.pickModel($0, of: about, in: thread) }
                MenuPicks(title: "Effort", choices: about.efforts, picked: about.effort) {
                    model.pickEffort($0, of: about, in: thread)
                }
            } label: {
                ModelWords(model: now, effort: about.effort)
                    .type(15)
                    .lineLimit(1)
                    .padding(.horizontal, 14)
                    .frame(height: 36)
                    .background(Color.button, in: .capsule)
                    .contentShape(.capsule)
            }
            .menuOrder(.fixed)
            .disabled(model.isAway(thread))
            .opacity(model.isAway(thread) ? 0.35 : 1)
            .accessibilityLabel("Model and effort")
        }
    }
}

private struct PickRow: View {
    let title: String
    let choices: [Choice]
    let picked: String?
    let pick: (String) -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Menu {
            ForEach(choices, id: \.id) { choice in
                Button { if choice.id != picked { pick(choice.id) } } label: {
                    if choice.id == picked { Label { Text(choice.label) } icon: { Image(menu: .check) } } else { Text(choice.label) }
                }
            }
        } label: {
            HStack(spacing: 8) {
                Text(title).type(16)
                Spacer(minLength: 12)
                Text(choices.first { $0.id == picked }?.label ?? picked ?? "Default")
                    .type(15.5)
                    .foregroundStyle(Color.text2)
                    .lineLimit(1)
                Icon(.choose, size: 17).foregroundStyle(Color.text3)
            }
            .frame(minHeight: 48)
            .contentShape(.rect)
            .opacity(enabled ? 1 : 0.4)
        }
        .menuOrder(.fixed)
    }
}

private struct UsageSection: View {
    let about: About

    var body: some View {
        SheetSection(title: "Use", detail: "") {
            if let context = about.context {
                Meter(
                    title: "Context", words: "\(short(context.used)) of \(short(context.limit))",
                    part: context.limit > 0 ? Double(context.used) / Double(context.limit) : 0)
            }
            ForEach(about.limits, id: \.label) { limit in
                Meter(title: limit.label, words: words(limit), part: Double(limit.usedPercent) / 100)
            }
        }
    }

    private func words(_ limit: Limit) -> String {
        let used = "\(Int(limit.usedPercent.rounded()))%"
        guard let resets = limit.resetsMs else { return used }
        let at = Date(timeIntervalSince1970: Double(resets) / 1000)
        let when = Calendar.current.isDateInToday(at)
            ? at.formatted(date: .omitted, time: .shortened)
            : at.formatted(.dateTime.weekday(.abbreviated).hour().minute())
        return "\(used), resets \(when)"
    }

    private func short(_ tokens: UInt64) -> String {
        if tokens < 1000 { return "\(tokens)" }
        if tokens < 1_000_000 { return "\(Int((Double(tokens) / 1000).rounded()))k" }
        return (Double(tokens) / 1_000_000).formatted(.number.precision(.fractionLength(0...1))) + "M"
    }
}

private struct Meter: View {
    let title: String
    let words: String
    let part: Double

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(title).type(15.5)
                Spacer(minLength: 12)
                Text(words).type(14).monospacedDigit().foregroundStyle(Color.text3)
            }
            Capsule().fill(.white.opacity(0.1)).frame(height: 4)
                .overlay(alignment: .leading) {
                    GeometryReader { room in
                        Capsule().fill(part >= 0.9 ? Color.failed : part >= 0.75 ? .moon : .text2)
                            .frame(width: room.size.width * min(max(part, 0), 1))
                    }
                }
                .accessibilityHidden(true)
        }
        .padding(.vertical, 11)
        .accessibilityElement(children: .combine)
    }
}
