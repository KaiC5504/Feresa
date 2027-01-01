import FeresaLink
import SwiftUI

/// A message on its way back into the box, as the chat goes back to before it.
struct PutBack {
    let item: String
    let written: Written
    var isIn = false
}

extension Model {
    /// Whether the owner is at the chat's end, where they see an answer come in.
    func follows(_ thread: String, atEnd: Bool) { phone?.follows(threadId: thread, atEnd: atEnd) }

    func rewindCheck(_ thread: String, _ item: String) async throws -> RewindCheck {
        #if DEBUG
        if let demo { return demo.rewind }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.rewindCheck(threadId: thread, itemId: item)
    }

    /// `losing` are the files changed outside the chat that the owner was told of.
    func rewind(_ thread: String, to row: Row, check: RewindCheck, files: Bool, losing: [String]) async throws {
        guard let phone, case .you(_, _, let pictureIds, _, _, _, _) = row.body else { return }
        var back = Written(text: check.videos?.text ?? check.text)
        back.videos = (check.videos?.names ?? []).enumerated().map { Video(again: $1, still: Stills.of(row.id, $0).still) }
        for id in pictureIds {
            // Read before the PC lets go of them, and without one of them nothing goes back.
            let data = try await phone.picture(threadId: thread, pictureId: id)
            guard let photo = await Photo.shrink(data).flatMap(Photo.init) else {
                throw PhoneError.Failed(message: "A picture of this message can't be read here. Rewind on \(pc(of: thread)).")
            }
            back.photos.append(photo)
        }
        rewinds[thread] = PutBack(item: row.id, written: back)
        do {
            try await phone.rewind(threadId: thread, itemId: row.id, files: files, losing: losing)
            putBack(thread)
            feel()
        } catch PhoneError.OutOfReach(let device) {
            // It may have happened all the same, which the page says once the PC is back.
            throw PhoneError.OutOfReach(device: device)
        } catch {
            rewinds[thread] = nil
            throw error
        }
    }

    /// The PC's page can say that the chat went back before its answer does, or in its place.
    func settleRewind(_ page: ChatPage) {
        guard let back = rewinds[page.threadId], page.about?.rewound != nil,
              !page.rows.contains(where: { $0.id == back.item }) else { return }
        putBack(page.threadId)
    }

    /// In front of what is written there by now.
    private func putBack(_ thread: String) {
        guard let back = rewinds[thread], !back.isIn else { return }
        rewinds[thread]?.isIn = true
        var mine = written[thread] ?? Written()
        mine.text = [back.written.text, mine.text].filter { !$0.isEmpty }.joined(separator: "\n")
        mine.photos = back.written.photos + mine.photos
        mine.videos = back.written.videos + mine.videos
        written[thread] = mine
    }

    func undoRewind(_ thread: String) async {
        guard await act(thread, { try await $0.rewindUndo(threadId: thread) }) else { return }
        feel()
        guard let back = rewinds.removeValue(forKey: thread), back.isIn, var mine = written[thread] else { return }
        // The message is in the chat again; what the owner made of it since stays.
        if mine.text == back.written.text {
            mine.text = ""
        } else if mine.text.hasPrefix(back.written.text + "\n") {
            mine.text.removeFirst(back.written.text.count + 1)
        }
        let photos = Set(back.written.photos.map(\.id))
        mine.photos.removeAll { photos.contains($0.id) }
        let videos = Set(back.written.videos.map(\.id))
        mine.videos.removeAll { videos.contains($0.id) }
        written[thread] = mine.isEmpty ? nil : mine
    }

    /// Whether a session forked from there can start with its files as they were; nil when the PC did not say.
    func forkCheck(_ thread: String, _ item: String) async -> Bool? {
        var files: Bool?
        await act(thread) { files = try await $0.forkCheck(threadId: thread, itemId: item) }
        return files
    }

    /// Goes on from a reply in a chat of its own, and opens that.
    func fork(_ thread: String, _ item: String, newSession: Bool) async {
        var made: String?
        await act(thread) {
            do {
                made = try await $0.fork(threadId: thread, itemId: item, newSession: newSession)
            } catch PhoneError.OutOfReach {
                throw PhoneError.Failed(message: "\(pc(of: thread).leading) did not answer. The fork may be on Home all the same, so look there first.")
            }
        }
        guard let made, path.last == .chat(thread: thread) else { return }
        feel()
        path = [.chat(thread: made)]
    }
}

/// A message of the owner's that the chat is to go back to.
struct RewindFrom: Identifiable {
    let row: Row
    var id: String { row.id }
}

/// Asks what goes back with the chat, and says what would be lost.
struct RewindPage: View {
    let thread: String
    let row: Row
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var check: RewindCheck?
    @State private var trouble: String?
    @State private var withFiles = true
    @State private var going = false
    /// Counts the looks at the files: what stood there is out of date once a rewind was refused.
    @State private var looks = 0
    @State private var height: CGFloat = 330
    @State private var foot: CGFloat = 90

    private var files: [RewindFile] { check?.files ?? [] }
    private var takesFiles: Bool { withFiles && !files.isEmpty }
    private var own: [String] { files.filter(\.own).map(\.path) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Text("Rewind to before this message?").type(21, .semibold).accessibilityAddTraits(.isHeader)
                Text("It goes back to the message box, and everything after it leaves the chat. You can undo this until you send.")
                    .type(15.5).foregroundStyle(Color.text2)
                choices.padding(.top, 4)
                if let trouble { Text(trouble).type(14.5).foregroundStyle(Color.failed) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.init(top: 30, leading: 20, bottom: 8, trailing: 20))
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Button(going ? "Rewinding…" : takesFiles ? "Rewind chat and files" : "Rewind chat", action: rewind)
                .buttonStyle(PillButton(main: true))
                .disabled(going || check == nil || model.isAway(thread))
                .padding(.init(top: 8, leading: 20, bottom: 12, trailing: 20))
                .background(Color.sheet)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { foot = $0 }
        }
        .foregroundStyle(Color.text1)
        .presentationDetents([.height(height + foot)])
        .presentationBackground(Color.sheet)
        .presentationCornerRadius(36)
        .presentationDragIndicator(.visible)
        .interactiveDismissDisabled(going)
        .task(id: looks) { await look() }
    }

    @ViewBuilder private var choices: some View {
        if let check {
            if !files.isEmpty {
                Choice(title: "Conversation only", detail: "The files stay as they are now.", picked: !withFiles) {
                    withFiles = false
                }
                Choice(
                    title: "Conversation and files",
                    detail: files.count == 1
                        ? "1 file goes back to how it was before this message."
                        : "\(files.count) files go back to how they were before this message.",
                    picked: withFiles
                ) { withFiles = true }
                if withFiles { fileList }
            } else {
                Text(check.stay ?? "No files have changed since this message.").type(15.5).foregroundStyle(Color.text2)
            }
        } else if trouble == nil {
            HStack(spacing: 10) {
                ProgressView()
                Text("Looking at which files changed…").type(15.5).foregroundStyle(Color.text2)
            }
        }
    }

    private var fileList: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(files, id: \.path) { file in
                HStack(spacing: 12) {
                    Text(file.path).type(13.5, .regular, .monospaced).foregroundStyle(Color.text2)
                        .lineLimit(1).truncationMode(.head)
                    Spacer(minLength: 0)
                    Text(file.removed ? "removed, it is new" : "goes back").type(13.5).foregroundStyle(Color.text3)
                        .fixedSize()
                }
            }
            if !own.isEmpty {
                Text((own.count == 1
                    ? "Also changed outside this chat, which would be lost: "
                    : "Also changed outside this chat, all of which would be lost: ") + own.joined(separator: ", "))
                    .type(14.5).foregroundStyle(Color.moon)
            }
            Text("Commits, pushes, files git ignores and anything outside this folder stay.")
                .type(14.5).foregroundStyle(Color.text3)
        }
        .padding(.top, 4)
    }

    private func look() async {
        check = nil
        do {
            check = try await model.rewindCheck(thread, row.id)
        } catch {
            if !Task.isCancelled { trouble = error.localizedDescription }
        }
    }

    private func rewind() {
        guard let check else { return }
        going = true
        trouble = nil
        Task {
            do {
                try await model.rewind(thread, to: row, check: check, files: takesFiles, losing: takesFiles ? own : [])
                dismiss()
            } catch PhoneError.OutOfReach(let device) {
                trouble = PhoneError.OutOfReach(device: device).localizedDescription
            } catch {
                trouble = error.localizedDescription
                looks += 1
            }
            going = false
        }
    }
}

private struct Choice: View {
    let title: String
    let detail: String
    let picked: Bool
    let pick: () -> Void

    var body: some View {
        Button(action: pick) {
            HStack(alignment: .top, spacing: 13) {
                Circle().strokeBorder(picked ? Color.text1 : Color(hex: 0x777777), lineWidth: picked ? 6 : 2)
                    .frame(width: 20, height: 20)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).type(16.5, .medium)
                    Text(detail).type(14.5).foregroundStyle(Color.text3)
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .padding(14)
            .background(Color.raised, in: .rect(cornerRadius: 18, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(picked ? Color.white.opacity(0.33) : .hair)
            }
        }
        .buttonStyle(SurfaceButton())
        .accessibilityAddTraits(picked ? .isSelected : [])
    }
}

/// On top of the message box after a rewind, until the next message is sent.
struct UndoStrip: View {
    let thread: String
    let rewound: Rewound
    @Environment(Model.self) private var model
    @State private var going = false

    var body: some View {
        HStack {
            Text(words).type(14.5).foregroundStyle(Color.text2)
            Spacer(minLength: 8)
            Button("Undo") {
                going = true
                Task {
                    await model.undoRewind(thread)
                    going = false
                }
            }
            .buttonStyle(LineButton())
            .disabled(going || model.isAway(thread))
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 44)
        // Its lower end is under the box.
        .padding(.bottom, 14)
        .background(Color.sheet, in: .rect(topLeadingRadius: 20, topTrailingRadius: 20, style: .continuous))
        .overlay {
            UnevenRoundedRectangle(topLeadingRadius: 20, topTrailingRadius: 20, style: .continuous)
                .strokeBorder(Color.hair2)
        }
        .padding(.horizontal, 8)
        .padding(.bottom, -14)
    }

    private var words: String {
        let messages = rewound.messages == 1 ? "1 message" : "\(rewound.messages) messages"
        let files = rewound.files == 1 ? "1 file" : "\(rewound.files) files"
        return "Rewound \(messages)" + (rewound.files == 0 ? "" : ", \(files) put back")
    }
}
