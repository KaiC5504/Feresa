import FeresaLink
import SwiftUI

/// What changed in one file, over the whole page. A swipe goes to the next one.
struct FilePage: View {
    let thread: String
    @State private var at: String?
    @Environment(Model.self) private var model

    init(thread: String, path: String) {
        self.thread = thread
        _at = State(initialValue: path)
    }

    var body: some View {
        let files = model.changed[thread] ?? []
        let now = files.first { $0.path == at }
        ScrollView(.horizontal) {
            LazyHStack(spacing: 0) {
                ForEach(files, id: \.path) { file in
                    DiffView(thread: thread, file: file).containerRelativeFrame(.horizontal)
                }
            }
            .scrollTargetLayout()
        }
        .scrollTargetBehavior(.paging)
        .scrollPosition(id: $at)
        .scrollIndicators(.hidden)
        .background(Color.page)
        .fadesUnderTitle()
        .chatBar(title: now?.name ?? "", project: now?.folder ?? "", mark: nil)
        .overlay(alignment: .bottom) {
            if files.count > 1, let place = files.firstIndex(where: { $0.path == at }) {
                Text("\(place + 1) of \(files.count)")
                    .type(14, .medium)
                    .monospacedDigit()
                    .contentTransition(.numericText())
                    .animation(.glide, value: place)
                    .foregroundStyle(Color.text2)
                    .padding(.horizontal, 16)
                    .frame(height: 36)
                    .glassEffect(.regular, in: .capsule)
                    .accessibilityLabel("File \(place + 1) of \(files.count)")
                    .accessibilityAdjustableAction { way in
                        let next = place + (way == .increment ? 1 : -1)
                        if files.indices.contains(next) { at = files[next].path }
                    }
            }
        }
    }
}

private struct DiffView: View {
    let thread: String
    let file: ChangedFile
    @Environment(Model.self) private var model
    @State private var diff: Diff?
    @State private var trouble: String?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .firstTextBaseline) {
                    Text(file.folder).foregroundStyle(Color.text3)
                    Spacer(minLength: 12)
                    Counts(added: file.added, removed: file.removed)
                }
                .type(14)
                .padding(.init(top: 14, leading: 16, bottom: 4, trailing: 16))
                if let diff {
                    if diff.hunks.isEmpty { words("There is no text to show.") }
                    ForEach(Array(rows(diff).enumerated()), id: \.offset) { _, row in
                        switch row {
                        case .place(let line):
                            Text("Line \(line)")
                                .type(13)
                                .foregroundStyle(Color.text3)
                                .padding(.init(top: 14, leading: 16, bottom: 6, trailing: 16))
                        case .line(let line): DiffRow(line: line)
                        }
                    }
                    if diff.cut { words("The rest is too long for the phone.") }
                } else {
                    words(trouble ?? (model.isAway(thread) ? "Can't reach \(model.pc(of: thread))" : "Opening…"))
                }
            }
            // Its last line stands clear of the count.
            .padding(.bottom, 60)
        }
        .task(id: model.isCurrent(thread)) {
            guard diff == nil else { return }
            do { diff = try await model.diff(thread, file.path) } catch PhoneError.OutOfReach {} catch {
                trouble = error.localizedDescription
            }
        }
    }

    private enum Piece {
        case place(UInt32)
        case line(DiffLine)
    }

    private func rows(_ diff: Diff) -> [Piece] {
        diff.hunks.flatMap { hunk in [.place(hunk.newStart)] + hunk.lines.map(Piece.line) }
    }

    private func words(_ text: String) -> some View {
        Text(text).type(15.5).foregroundStyle(Color.text3).padding(16)
    }
}

private struct DiffRow: View {
    let line: DiffLine

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(sign).foregroundStyle(colour).accessibilityLabel(label)
            Text(line.text.isEmpty ? " " : line.text)
                .foregroundStyle(line.kind == .context ? Color.text2 : .text1)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .type(13, .regular, .monospaced)
        .padding(.horizontal, 16)
        .padding(.vertical, 1.5)
        .background(line.kind == .context ? .clear : colour.opacity(0.13))
    }

    private var sign: String { line.kind == .add ? "+" : line.kind == .del ? "−" : " " }
    private var label: String { line.kind == .add ? "Added" : line.kind == .del ? "Removed" : "" }
    private var colour: Color { line.kind == .add ? .added : line.kind == .del ? .failed : .text3 }
}
