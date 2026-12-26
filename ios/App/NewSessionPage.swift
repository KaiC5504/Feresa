import FeresaLink
import SwiftUI

/// Where a session starts, with room for a long message.
struct NewSessionPage: View {
    @Environment(Model.self) private var model
    @State private var addingPhotos = false
    @State private var loading = 0
    @State private var pickingIssue = false
    @State private var sending = false
    @FocusState private var writing: Bool

    private static let key = Model.newSession
    private var written: Written { model.written[Self.key] ?? Written() }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.hasSeveral {
                DeviceChips(picked: model.startDevice?.id) { model.pick($0) }.padding(.top, 14)
            }
            if let picks = model.startPicks, !picks.options.projects.isEmpty {
                projects(picks)
                message
                if !written.photos.isEmpty || loading > 0 { PhotoStrip(key: Self.key, loading: loading) }
                trouble
                bottom(picks)
            } else {
                Text(nothing)
                    .foregroundStyle(Color.text2)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.init(top: 150, leading: 40, bottom: 0, trailing: 40))
                Spacer(minLength: 0)
            }
        }
        .background(alignment: .top) { Sky().padding(.top, -110).ignoresSafeArea() }
        .background(Color.page)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Text("New session").type(20, .semibold).tracking(-0.3).fixedSize()
                    .accessibilityAddTraits(.isHeader)
            }
            .sharedBackgroundVisibility(.hidden)
        }
        .toolbarBackgroundVisibility(.hidden, for: .navigationBar)
        .takesPhotos(for: Self.key, picking: $addingPhotos, loading: $loading)
        .sheet(isPresented: $pickingIssue) {
            if let project = model.startPicks?.project { IssueSheet(project: project) }
        }
        // It would stand over the cover.
        .onChange(of: model.lock.covers) { _, covers in if covers { pickingIssue = false } }
        .task(id: Asked(device: model.startDevice?.id, current: model.startDevice?.current == true)) {
            await model.readStartOptions()
        }
        .task {
            #if DEBUG
            if DemoScreen.asked == .issues { return pickingIssue = true }
            #endif
            writing = true
        }
        .onDisappear {
            // A page that comes back at once, with why its session did not start, is there before this one goes.
            if model.path.last != .newSession { model.chatTrouble[Self.key] = nil }
        }
    }

    private struct Asked: Equatable {
        let device: String?
        let current: Bool
    }

    private var isAway: Bool { model.startDevice?.isAway ?? model.away }

    private var nothing: String {
        let pc = model.name(model.startDevice)
        if let trouble = model.chatTrouble[Self.key] { return trouble }
        if model.startPicks != nil { return "Add a project in Feresa on \(pc) first." }
        return isAway ? "Can't reach \(pc), and its projects are not on your iPhone yet." : "Asking \(pc)…"
    }

    private func projects(_ picks: StartPicks) -> some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(picks.options.projects, id: \.id) { project in
                    let on = project.id == picks.project?.id
                    Button(project.name) { withAnimation(.glide) { model.pick(project) } }
                        .buttonStyle(ChipButton(on: on))
                        .accessibilityAddTraits(on ? .isSelected : [])
                }
                if let issue = picks.issue {
                    Button { withAnimation(.glide) { model.pick(OpenIssue?.none) } } label: {
                        HStack(spacing: 7) {
                            Text("#\(String(issue.number))")
                            Image(systemName: "xmark").type(11, .bold)
                        }
                    }
                    .buttonStyle(ChipButton(on: true))
                    .accessibilityLabel("Issue \(issue.number), remove")
                } else if picks.project?.hasIssues == true {
                    Button { pickingIssue = true } label: {
                        HStack(spacing: 7) {
                            Image(systemName: "plus").type(13, .semibold)
                            Text("Issue")
                        }
                    }
                    .buttonStyle(ChipButton())
                    .accessibilityLabel("Start from an issue")
                }
            }
            .padding(.horizontal, 20)
        }
        .scrollIndicators(.hidden)
        .padding(.top, model.hasSeveral ? 4 : 14)
    }

    private var message: some View {
        TextEditor(text: Binding { written.text } set: { model.written[Self.key, default: .init()].text = $0 })
            .type(20)
            .focused($writing)
            .scrollContentBackground(.hidden)
            .overlay(alignment: .topLeading) {
                if written.text.isEmpty {
                    Text("What should Claude do?")
                        .type(20)
                        .foregroundStyle(Color.text3)
                        .padding(.init(top: 8, leading: 5, bottom: 0, trailing: 0))
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .accessibilityLabel("Message")
            .padding(.horizontal, 19)
            .padding(.top, 12)
            .frame(maxHeight: .infinity)
    }

    @ViewBuilder private var trouble: some View {
        if let trouble = model.chatTrouble[Self.key] {
            Text(trouble).type(14.5).foregroundStyle(Color.failed).padding(.init(top: 8, leading: 24, bottom: 0, trailing: 24))
        } else if isAway {
            Text("\(model.name(model.startDevice).leading) is out of reach. The session starts when it is back.")
                .type(14.5).foregroundStyle(Color.text3)
                .padding(.init(top: 8, leading: 24, bottom: 0, trailing: 24))
        }
    }

    private func bottom(_ picks: StartPicks) -> some View {
        HStack(spacing: 0) {
            ScrollView(.horizontal) {
                HStack(spacing: 8) {
                    Button { addingPhotos = true } label: { Image(systemName: "photo").type(14, .medium).padding(.horizontal, -4) }
                        .buttonStyle(ChipButton())
                        .disabled(!Photo.fit(written, loading: loading))
                        .accessibilityLabel("Add photos")
                    if let now = picks.options.models.first(where: { $0.id == picks.model }) {
                        Menu {
                            MenuPicks(
                                title: "Model", choices: picks.options.models.map { Choice(id: $0.id, label: $0.label) },
                                picked: picks.model
                            ) { model.startDraft.model = $0 }
                            MenuPicks(title: "Effort", choices: picks.efforts, picked: picks.effort) {
                                model.startDraft.effort = $0
                            }
                        } label: {
                            Chip { ModelWords(model: now, effort: picks.effort) }
                        }
                        .menuOrder(.fixed)
                        .accessibilityLabel("Model and effort")
                    }
                    if let now = picks.options.modes.first(where: { $0.id == picks.mode }) {
                        Menu {
                            MenuPicks(title: "Mode", choices: picks.options.modes, picked: picks.mode) {
                                model.startDraft.mode = $0
                            }
                        } label: {
                            Chip { Text(now.label) }
                        }
                        .menuOrder(.fixed)
                        .accessibilityLabel("Mode")
                        .accessibilityValue(now.label)
                    }
                    if picks.project?.isGit == true {
                        Button("Worktree") { model.startDraft.worktree.toggle() }
                            .buttonStyle(ChipButton(on: picks.worktree))
                            // A session from an issue always has one.
                            .allowsHitTesting(picks.issue == nil)
                            .accessibilityAddTraits(picks.worktree ? .isSelected : [])
                    }
                }
                .padding(.leading, 20)
                .padding(.trailing, 16)
            }
            .scrollIndicators(.hidden)
            .mask {
                HStack(spacing: 0) {
                    Color.black
                    LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: 24)
                }
            }
            Button("Send", systemImage: "arrow.up") {
                sending = true
                Task {
                    await model.startSession()
                    sending = false
                }
            }
            .labelStyle(.iconOnly)
            .buttonStyle(SendButton())
            .disabled(written.isEmpty || loading > 0 || sending)
            .padding(.trailing, 16)
        }
        .padding(.vertical, 10)
    }
}

/// The model's name and its effort, in a chip.
struct ModelWords: View {
    let model: ModelChoice
    let effort: String?

    var body: some View {
        HStack(spacing: 5) {
            Text(model.label).foregroundStyle(Color.text1)
            if let effort = model.efforts.first(where: { $0.id == effort }) {
                Text(effort.label).foregroundStyle(Color.text3)
            }
        }
    }
}

struct MenuPicks: View {
    let title: String
    let choices: [Choice]
    let picked: String?
    let pick: (String) -> Void

    var body: some View {
        if !choices.isEmpty {
            Picker(title, selection: Binding { picked } set: { if let id = $0, id != picked { pick(id) } }) {
                ForEach(choices, id: \.id) { Text($0.label).tag(String?.some($0.id)) }
            }
            .pickerStyle(.inline)
        }
    }
}

struct Chip<Words: View>: View {
    var on = false
    @ViewBuilder let words: Words

    var body: some View {
        words
            .type(15, .medium)
            .foregroundStyle(on ? Color.well : .text2)
            .lineLimit(1)
            .padding(.horizontal, 14)
            .frame(height: 36)
            .background(on ? Color.text1 : .raised, in: .capsule)
            .overlay(Capsule().strokeBorder(Color.hair))
            // Small to look at, as large to touch as any other button.
            .padding(.vertical, 4)
            .contentShape(.rect)
    }
}

struct ChipButton: ButtonStyle {
    var on = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        Chip(on: on) { configuration.label }
            .opacity(enabled ? 1 : 0.4)
            .modifier(Squash(pressed: configuration.isPressed))
    }
}

private struct SendButton: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(18, .bold)
            .foregroundStyle(enabled ? Color.page : .text3)
            .frame(width: 44, height: 44)
            .background(enabled ? Color.text1 : .button, in: .circle)
            .contentShape(.circle)
            .modifier(Squash(pressed: configuration.isPressed, to: 0.9))
    }
}

/// The project's open issues; a tap picks one.
private struct IssueSheet: View {
    let project: StartProject
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""
    @State private var issues: [OpenIssue]?
    @State private var trouble: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Start from an issue").type(20, .semibold).tracking(-0.3)
                .accessibilityAddTraits(.isHeader)
                .padding(.init(top: 26, leading: 20, bottom: 14, trailing: 20))
            HStack(spacing: 9) {
                Image(systemName: "magnifyingglass").type(15).foregroundStyle(Color.text3)
                TextField("Search", text: $query, prompt: Text("Search \(project.name)").foregroundStyle(Color.text3))
                    .type(17)
                    .submitLabel(.search)
                    .autocorrectionDisabled()
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 46)
            .background(Color.composer, in: .capsule)
            .overlay(Capsule().strokeBorder(Color.hair2))
            .padding(.horizontal, 16)
            ScrollView {
                if let trouble {
                    words(trouble)
                } else if let issues {
                    if issues.isEmpty { words(query.isEmpty ? "No open issues." : "No open issue matches.") }
                    LazyVStack(spacing: 0) {
                        ForEach(issues, id: \.number) { issue in
                            Button {
                                model.pick(issue)
                                dismiss()
                            } label: { row(issue) }
                                .buttonStyle(SurfaceButton())
                        }
                    }
                    .padding(.vertical, 8)
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.top, 60)
                }
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .foregroundStyle(Color.text1)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color.surface)
        .task(id: query) {
            // Each letter would be a search of its own on GitHub.
            if !query.isEmpty { try? await Task.sleep(for: .milliseconds(400)) }
            guard !Task.isCancelled else { return }
            do {
                let found = try await model.issues(of: project.id, matching: query)
                if Task.isCancelled { return }
                (issues, trouble) = (found, nil)
            } catch {
                if !Task.isCancelled { trouble = error.localizedDescription }
            }
        }
    }

    private func words(_ text: String) -> some View {
        Text(text).type(15.5).foregroundStyle(Color.text2).multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.init(top: 60, leading: 40, bottom: 0, trailing: 40))
    }

    private func row(_ issue: OpenIssue) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(issue.title).type(16.5, .medium).lineLimit(2).multilineTextAlignment(.leading)
            Text(
                (["#\(issue.number)"] + issue.labels + (issue.hasSession ? ["has a session"] : []))
                    .joined(separator: ", ")
            )
            .type(14).foregroundStyle(Color.text3).lineLimit(1)
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .padding(.horizontal, 20)
        .padding(.vertical, 9)
    }
}
