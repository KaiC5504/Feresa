import FeresaLink
import SwiftUI

/// Where a session starts: an empty page with a greeting, and the message box at its end.
struct NewSessionPage: View {
    @Environment(Model.self) private var model
    @State private var addingPhotos = false
    @State private var loading = 0
    @State private var pickingIssue = false
    @State private var sending = false
    /// How tall what stands over the box is.
    @State private var above: CGFloat = 0
    @ScaledMetric(relativeTo: .body) private var line: CGFloat = 22

    private static let key = Model.newSession
    private var written: Written { model.written[Self.key] ?? Written() }

    var body: some View {
        let picks = model.startPicks.flatMap { $0.options.projects.isEmpty ? nil : $0 }
        GeometryReader { page in
            VStack(spacing: 0) {
                // A long message takes the greeting's place.
                ViewThatFits(in: .vertical) {
                    if picks == nil {
                        Text(nothing).foregroundStyle(Color.text2).multilineTextAlignment(.center).padding(.horizontal, 40)
                    } else {
                        Greeting().padding(.vertical, 12)
                    }
                    Color.clear
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                VStack(alignment: .leading, spacing: 0) {
                    VStack(alignment: .leading, spacing: 0) {
                        if picks != nil { trouble }
                        words(picks)
                    }
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { above = $0 }
                    if let picks { box(picks, lines: lines(in: page.size.height)).keepsKeyboard() }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .layoutPriority(1)
            }
        }
        .background(alignment: .top) { Sky().padding(.top, -(62 + ChatBar.height)) }
        // The keyboard's round corners show what is behind it.
        .background { Color.page.ignoresSafeArea() }
        .chatBar(title: "", project: "", mark: nil)
        .takesPhotos(for: Self.key, picking: $addingPhotos, loading: $loading)
        .sheet(isPresented: $pickingIssue) {
            if let project = model.startPicks?.project { IssueSheet(project: project) }
        }
        // It would stand over the cover.
        .onChange(of: model.lock.covers) { _, covers in if covers { pickingIssue = false } }
        .task(id: Asked(device: model.startDevice?.id, current: model.startDevice?.current == true)) {
            await model.readStartOptions()
        }
        #if DEBUG
        .task { pickingIssue = DemoScreen.asked == .issues }
        #endif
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

    @ViewBuilder private var trouble: some View {
        if let trouble = model.chatTrouble[Self.key] {
            Text(trouble).type(14.5).foregroundStyle(Color.failed).padding(.horizontal, 8).padding(.bottom, 6)
        } else if isAway {
            Text("\(model.name(model.startDevice).leading) is out of reach. The session starts when it is back.")
                .type(14.5).foregroundStyle(Color.text3).padding(.horizontal, 8).padding(.bottom, 6)
        }
    }

    /// Where the session runs and what it is about.
    private func words(_ picks: StartPicks?) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 0) {
                place(picks)
                Spacer(minLength: 0)
                if let picks { worktree(picks) }
            }
            ScrollView(.horizontal) {
                HStack(spacing: 0) {
                    place(picks)
                    if let picks { worktree(picks) }
                }
            }
            .scrollIndicators(.hidden)
        }
    }

    @ViewBuilder private func place(_ picks: StartPicks?) -> some View {
        if let picks, let project = picks.project {
            Menu {
                MenuPicks(
                    title: "Project", choices: picks.options.projects.map { Choice(id: $0.id, label: $0.name) },
                    picked: project.id
                ) { id in
                    if let project = picks.options.projects.first(where: { $0.id == id }) { model.pick(project) }
                }
            } label: {
                Word(icon: "folder", text: project.name, on: true)
            }
            .menuOrder(.fixed)
            .accessibilityLabel("Project")
            .keepsKeyboard()
            .accessibilityValue(project.name)
        }
        if model.hasSeveral, let device = model.startDevice {
            Menu {
                MenuPicks(
                    title: "Device",
                    choices: model.home.devices.map { Choice(id: $0.id, label: $0.isAway ? "\($0.name), off" : $0.name) },
                    picked: device.id
                ) { id in if let device = model.device(id) { model.pick(device) } }
            } label: {
                Word(icon: device.icon, text: device.name)
            }
            .menuOrder(.fixed)
            .accessibilityLabel("Device")
            .keepsKeyboard()
            .accessibilityValue(device.name)
        }
        if let issue = picks?.issue {
            Button { model.pick(OpenIssue?.none) } label: {
                Word(icon: "xmark", text: "#\(String(issue.number))", on: true)
            }
            .buttonStyle(WordButton())
            .keepsKeyboard()
            .accessibilityLabel("Issue \(issue.number), remove")
        } else if picks?.project?.hasIssues == true {
            Button { pickingIssue = true } label: { Word(icon: "plus", text: "Issue", dim: true) }
                .buttonStyle(WordButton())
                .keepsKeyboard()
                .accessibilityLabel("Start from an issue")
        }
    }

    @ViewBuilder private func worktree(_ picks: StartPicks) -> some View {
        if picks.project?.isGit == true {
            Button { model.startDraft.worktree.toggle() } label: {
                Word(icon: "arrow.triangle.branch", text: "Worktree", on: picks.worktree, dim: !picks.worktree)
            }
            .buttonStyle(WordButton())
            // A session from an issue always has one.
            .allowsHitTesting(picks.issue == nil)
            .keepsKeyboard()
            .accessibilityAddTraits(picks.worktree ? .isSelected : [])
        }
    }

    private func box(_ picks: StartPicks, lines: Int) -> some View {
        WriteBox(
            key: Self.key, prompt: "What should Claude do?", picking: $addingPhotos, loading: loading, lines: lines
        ) {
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
                    ModelWords(model: now, effort: picks.effort).modifier(InBox())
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
                    Text(now.label).foregroundStyle(Color.text1).modifier(InBox())
                }
                .menuOrder(.fixed)
                .accessibilityLabel("Mode")
                .accessibilityValue(now.label)
            }
        } button: {
            BoxButton {
                sending = true
                Task {
                    await model.startSession()
                    sending = false
                }
            }
            .disabled(written.isEmpty || loading > 0 || sending)
        }
    }

    /// As many as the page has room for, so that the words and the buttons stay in view.
    private func lines(in room: CGFloat) -> Int {
        let photos: CGFloat = written.photos.isEmpty && loading == 0 ? 0 : 86
        return max(3, Int((room - above - photos - 110) / line))
    }
}

/// A choice over the box, with nothing around it.
private struct Word: View {
    let icon: String
    let text: String
    var on = false
    var dim = false

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: icon).type(13, .medium)
            Text(text)
        }
        .type(15, .medium)
        .foregroundStyle(on ? Color.text1 : dim ? .text3 : .text2)
        .lineLimit(1)
        .fixedSize()
        .padding(.horizontal, 8)
        .frame(minHeight: 44)
        .contentShape(.rect)
    }
}

private struct WordButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.modifier(Squash(pressed: configuration.isPressed))
    }
}

private struct InBox: ViewModifier {
    func body(content: Content) -> some View {
        content.type(15, .medium).lineLimit(1).padding(.horizontal, 8).frame(minHeight: 44).contentShape(.rect)
    }
}

/// The model's name and its effort.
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
            .keepsKeyboard()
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
