import FeresaLink
import SwiftUI

/// What the session changed, file by file.
struct ChangesPlace: View {
    let thread: String
    @Binding var barFolded: Bool
    @Environment(Model.self) private var model
    @State private var trouble: String?

    var body: some View {
        let files = model.changed[thread]
        ScrollView {
            if let files, !files.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    head(files)
                    LazyVStack(spacing: 0) {
                        ForEach(files, id: \.path) { file in
                            Button { model.path.append(.file(thread: thread, path: file.path)) } label: {
                                FileRow(file: file, isLast: file.path == files.last?.path)
                            }
                            .buttonStyle(SurfaceButton())
                        }
                    }
                }
            } else {
                Text(files != nil ? "Nothing changed yet" : trouble ?? (model.isAway(thread) ? "Can't reach \(model.pc(of: thread))" : "Looking…"))
                    .foregroundStyle(Color.text2)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.init(top: 180, leading: 40, bottom: 0, trailing: 40))
            }
        }
        .scrollIndicators(.hidden)
        .refreshable { await read() }
        .foldsBar($barFolded)
        .background(Color.page)
        .fadesUnderTitle()
        .safeAreaInset(edge: .bottom, spacing: 0) { Color.clear.frame(height: 0).overBar() }
        .task(id: model.isCurrent(thread)) { await read() }
    }

    private func head(_ files: [ChangedFile]) -> some View {
        HStack {
            Text(files.count == 1 ? "1 file" : "\(files.count) files").accessibilityAddTraits(.isHeader)
            Spacer()
            Counts(added: files.reduce(0) { $0 + $1.added }, removed: files.reduce(0) { $0 + $1.removed })
        }
        .type(14, .semibold)
        .foregroundStyle(Color.text3)
        .padding(.init(top: 14, leading: 24, bottom: 4, trailing: 24))
    }

    private func read() async {
        do {
            model.changed[thread] = try await model.changes(thread)
            trouble = nil
        } catch PhoneError.OutOfReach {
            trouble = nil
        } catch {
            trouble = error.localizedDescription
        }
    }
}

/// How many lines came and went.
struct Counts: View {
    let added: UInt32
    let removed: UInt32

    var body: some View {
        HStack(spacing: 7) {
            if added > 0 { Text("+\(added)").foregroundStyle(Color.added).accessibilityLabel("\(added) lines added") }
            if removed > 0 { Text("−\(removed)").foregroundStyle(Color.failed).accessibilityLabel("\(removed) lines removed") }
        }
        .monospacedDigit()
        .fixedSize()
    }
}

private struct FileRow: View {
    let file: ChangedFile
    let isLast: Bool

    var body: some View {
        HStack(spacing: 14) {
            Icon(.file, size: 22).foregroundStyle(Color.text3)
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(file.name)
                        .type(17, .semibold)
                        .strikethrough(file.change == .deleted)
                        .foregroundStyle(file.change == .deleted ? Color.text3 : .text1)
                    if !file.folder.isEmpty {
                        Text(file.folder).type(15).foregroundStyle(Color.text3).truncationMode(.head)
                    }
                }
                .lineLimit(1)
                Spacer(minLength: 0)
                Group {
                    if file.binary { Text("Not text").foregroundStyle(Color.text3) } else { Counts(added: file.added, removed: file.removed) }
                }
                .type(14)
            }
            .padding(.vertical, 11)
            .frame(minHeight: 66)
            .overlay(alignment: .bottom) { if !isLast { Rectangle().fill(Color.hair).frame(height: 1) } }
        }
        .padding(.horizontal, 22)
        .accessibilityElement(children: .combine)
    }
}

extension ChangedFile {
    var name: String { path.split(separator: "/").last.map(String.init) ?? path }
    var folder: String { path.split(separator: "/").dropLast().joined(separator: "/") }
}
