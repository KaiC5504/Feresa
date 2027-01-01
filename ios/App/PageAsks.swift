import AVFoundation
import FeresaLink
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

extension PageAsk: @retroactive Identifiable {}

extension View {
    /// What a page asks outside of its picture: its questions in the middle, its lists and its wish for files from below.
    /// Nothing is up while it is `covered`; it comes back after that.
    func pageAsks(_ ask: PageAsk?, covered: Bool, in thread: String, pc: String, reply: @escaping (PageAsk, PageReply) async -> Bool) -> some View {
        modifier(PageAsks(ask: ask, covered: covered, thread: thread, pc: pc, reply: reply))
    }
}

private struct PageAsks: ViewModifier {
    let ask: PageAsk?
    let covered: Bool
    let thread: String
    let pc: String
    /// False when it did not get there, and the page still asks.
    let reply: (PageAsk, PageReply) async -> Bool
    /// The one that has its answer, which the PC may not have heard yet.
    @State private var answered: String?
    @State private var sheet: PageAsk?
    @State private var box: PageAsk?
    /// What putting the sheet away comes to, where that is not No.
    @State private var left: PageReply?

    private var open: PageAsk? { covered ? nil : ask.flatMap { $0.id == answered ? nil : $0 } }

    func body(content: Content) -> some View {
        content
            // iOS sets it only when the owner puts the sheet away.
            .sheet(item: Binding { sheet } set: { if $0 == nil, let sheet { answer(sheet, left ?? .no) } }) { ask in
                switch ask.what {
                case .list(let title, let options, let several):
                    ListAsk(title: title, options: options, several: several) { answer(ask, $0) }
                case .files(let several, let accepts, let folder):
                    FilesAsk(thread: thread, several: several, accepts: accepts, folder: folder) { answer(ask, .files(files: $0)) }
                case .moment(let title, let of, let value, let min, let max, let step, let from, let required):
                    MomentAsk(title: title, field: Moment(of: of, min: min, max: max, step: step, from: from), value: value, required: required) {
                        answer(ask, .text(text: $0))
                    }
                case .color(let title, let value):
                    ColorAsk(title: title, value: value) { left = $0.map { .text(text: $0) } } close: { answer(ask, left ?? .no) }
                default: EmptyView()
                }
            }
            .fullScreenCover(item: $box) { ask in
                QuestionBox(ask: ask, pc: pc) { reply in
                    if let reply { answer(ask, reply) } else { answered = ask.id }
                }
                .id(ask.id)
            }
            .task(id: Turn(open: open?.id, isOver: covered || shown == answered)) {
                // For a moment nothing is told while the page is laid out anew, and what is typed or on its way would go.
                if open == nil, shown != nil, !covered, shown != answered {
                    do { try await Task.sleep(for: .seconds(1)) } catch { return }
                }
                let next = open.flatMap { $0.isSheet ? $0 : nil }
                if next?.id != sheet?.id { left = nil }
                sheet = next
                // It would slide in from below; the box comes in by itself.
                var at = Transaction()
                at.disablesAnimations = true
                withTransaction(at) { box = open.flatMap { $0.isSheet ? nil : $0 } }
            }
    }

    private struct Turn: Equatable {
        let open: String?
        let isOver: Bool
    }

    private var shown: String? { (sheet ?? box)?.id }

    private func answer(_ ask: PageAsk, _ given: PageReply) {
        answered = ask.id
        (sheet, left) = (nil, nil)
        Task {
            // It comes up again, unless another has come meanwhile.
            if await !reply(ask, given), answered == ask.id { answered = nil }
        }
    }
}

private extension PageAsk {
    var isSheet: Bool {
        switch what {
        case .list, .files, .moment, .color: true
        case .words, .signIn, .unknown: false
        }
    }
}

/// An alert or a question, in the middle.
private struct QuestionBox: View {
    let ask: PageAsk
    let pc: String
    /// Nil where the page cannot be answered from here.
    let answer: (PageReply?) -> Void
    @State private var text = ""
    @State private var user = ""
    @State private var password = ""
    @State private var there = false
    /// It can come up under a finger that was about to press something else.
    @State private var ready = false
    @FocusState private var at: Field?
    @Environment(\.accessibilityReduceMotion) private var still

    private enum Field { case first, password }

    var body: some View {
        ZStack {
            Color.black.opacity(there ? 0.5 : 0).ignoresSafeArea().accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 0) {
                ViewThatFits(in: .vertical) {
                    words
                    ScrollView { words }
                }
                fields
                HStack(spacing: 10) {
                    if let no { Button(no) { leave(.no) }.buttonStyle(WideButton()) }
                    Button(yes) { leave(given) }.buttonStyle(WideButton(white: true))
                }
                .padding(.top, 20)
                .allowsHitTesting(ready)
            }
            .padding(.init(top: 24, leading: 18, bottom: 18, trailing: 18))
            .background {
                RoundedRectangle(cornerRadius: 36, style: .continuous).fill(Color.composer)
                RoundedRectangle(cornerRadius: 36, style: .continuous).strokeBorder(.white.opacity(0.1))
            }
            .frame(maxWidth: 340)
            .padding(.horizontal, 28)
            .padding(.vertical, 12)
            .scaleEffect(there || still ? 1 : 1.1)
            .opacity(there ? 1 : 0)
        }
        .foregroundStyle(Color.text1)
        .presentationBackground(.clear)
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape) { if no != nil { leave(.no) } }
        .task {
            if case .words(_, _, _, _, let value?) = ask.what { text = value }
            if hasField { at = .first }
            withAnimation(.easeOut(duration: 0.2)) { there = true }
            try? await Task.sleep(for: .milliseconds(450))
            ready = true
        }
    }

    private func leave(_ reply: PageReply?) {
        ready = false
        at = nil
        withAnimation(.easeOut(duration: 0.15)) { there = false } completion: { answer(reply) }
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title).type(18, .semibold).accessibilityAddTraits(.isHeader)
            if !detail.isEmpty { Text(detail).type(16).foregroundStyle(Color.text2) }
        }
        .padding(.horizontal, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var fields: some View {
        switch ask.what {
        case .words(_, _, _, _, .some):
            field(TextField(detail.isEmpty ? title : detail, text: $text, prompt: Text(verbatim: ""))).focused($at, equals: .first)
                .accessibilityLabel(detail.isEmpty ? title : detail)
                .submitLabel(.done).onSubmit { leave(given) }
        case .signIn:
            field(TextField("User name", text: $user)).focused($at, equals: .first)
                .textContentType(.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                .submitLabel(.next).onSubmit { at = .password }
            field(SecureField("Password", text: $password)).focused($at, equals: .password)
                .textContentType(.password).submitLabel(.go).onSubmit { leave(given) }
        default: EmptyView()
        }
    }

    private func field(_ field: some View) -> some View {
        field
            .type(17)
            .padding(.horizontal, 16)
            .frame(minHeight: 48)
            .background(Color.well, in: .capsule)
            .padding(.top, 14)
    }

    private var hasField: Bool {
        switch ask.what {
        case .words(_, _, _, _, .some), .signIn: true
        default: false
        }
    }

    private var title: String {
        switch ask.what {
        case .words(let title, _, _, _, _), .signIn(let title, _): title
        default: "This page needs an answer"
        }
    }

    private var detail: String {
        switch ask.what {
        case .words(_, let text, _, _, _), .signIn(_, let text): text
        default: "\(pc.leading) runs a newer Feresa. Answer this one there, or update the app."
        }
    }

    private var yes: String {
        switch ask.what {
        case .words(_, _, let yes, _, _): yes
        case .signIn: "Sign in"
        default: "OK"
        }
    }

    private var no: String? {
        switch ask.what {
        case .words(_, _, _, let no, _): no
        case .signIn: "Cancel"
        default: nil
        }
    }

    private var given: PageReply? {
        switch ask.what {
        case .words(_, _, _, _, let value): value == nil ? .yes : .text(text: text)
        case .signIn: .signIn(user: user, password: password)
        default: nil
        }
    }
}

/// A drop-down list, where one tap picks, or a list to tick several in.
private struct ListAsk: View {
    let title: String
    let options: [PageOption]
    let several: Bool
    let give: (PageReply) -> Void
    @State private var ticked: Set<Int>
    @State private var query = ""
    @State private var height: CGFloat = 0

    init(title: String, options: [PageOption], several: Bool, give: @escaping (PageReply) -> Void) {
        (self.title, self.options, self.several, self.give) = (title, options, several, give)
        _ticked = State(initialValue: Set(options.indices.filter { options[$0].chosen }))
    }

    private static let long = 12
    private var isLong: Bool { options.count > Self.long }
    private var found: [Int] {
        options.indices.filter { query.isEmpty || options[$0].text.localizedStandardContains(query) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title.isEmpty ? several ? "Choose some" : "Choose one" : title).type(20, .semibold).tracking(-0.3)
                .lineLimit(2)
                .accessibilityAddTraits(.isHeader)
                .padding(.init(top: 28, leading: 20, bottom: 10, trailing: 20))
            if isLong { search }
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        let found = found
                        ForEach(Array(found.enumerated()), id: \.element) { at, option in
                            if let group = options[option].group, at == 0 || options[found[at - 1]].group != group {
                                Text(group).type(14, .medium).foregroundStyle(Color.text3)
                                    .accessibilityAddTraits(.isHeader)
                                    .padding(.init(top: 14, leading: 20, bottom: 4, trailing: 20))
                            }
                            row(option)
                        }
                        if found.isEmpty {
                            Text("Nothing here has that name.").type(16).foregroundStyle(Color.text2).padding(20)
                        }
                    }
                    .padding(.bottom, 16)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .scrollDismissesKeyboard(.immediately)
                .onAppear { if isLong, query.isEmpty, let chosen = options.firstIndex(where: \.chosen) { scroll.scrollTo(chosen, anchor: .center) } }
                // Scrolled down, it could stay below the few that a search leaves and show nothing.
                .id(query)
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if several {
                Button("Done") { give(.picks(at: ticked.sorted().map(UInt32.init))) }
                    .buttonStyle(WideButton(white: true))
                    .padding(.init(top: 8, leading: 20, bottom: 12, trailing: 20))
                    .background(Color.sheet)
            }
        }
        .foregroundStyle(Color.text1)
        .presentationDetents(isLong || height == 0 ? [.medium, .large] : [.height(min(height + (several ? 144 : 72), 560)), .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color.sheet)
    }

    private var search: some View {
        TextField("Search", text: $query, prompt: Text("Search").foregroundStyle(Color.text3))
            .type(17)
            .autocorrectionDisabled()
            .submitLabel(.done)
            .padding(.horizontal, 18)
            .frame(minHeight: 46)
            .background(Color.well, in: .capsule)
            .padding(.init(top: 0, leading: 16, bottom: 8, trailing: 16))
    }

    private func row(_ at: Int) -> some View {
        let option = options[at]
        let on = ticked.contains(at)
        return Button {
            if several { ticked.formSymmetricDifference([at]) } else { give(.pick(at: UInt32(at))) }
        } label: {
            HStack(spacing: 12) {
                Text(option.text.isEmpty ? "None" : option.text).type(17).multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                if several || on { Icon(.check, size: 20).opacity(on ? 1 : 0) }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            .frame(minHeight: 52)
        }
        .buttonStyle(SurfaceButton())
        .disabled(option.disabled)
        .opacity(option.disabled ? 0.4 : 1)
        .accessibilityAddTraits(on ? .isSelected : [])
        .id(at)
    }
}

/// The phone's photos and files, or a whole folder, for a page that wants some.
private struct FilesAsk: View {
    let thread: String
    let several: Bool
    let accepts: PageAccepts
    let folder: Bool
    let give: ([String]) -> Void
    @Environment(Model.self) private var model
    @Environment(\.openURL) private var openURL
    @State private var pickingPhotos = false
    @State private var pickingFiles = false
    @State private var shooting = false
    /// iOS keeps the camera from Feresa.
    @State private var isCameraOff = false
    @State private var picked: [PhotosPickerItem] = []
    @State private var sending: (done: Int, of: Int)?
    @State private var trouble: String?
    @State private var work: Task<Void, Never>?
    /// A folder that broke off goes on with what the PC does not have yet.
    @State private var begun: (folder: URL, id: String, given: Set<URL>)?

    init(thread: String, several: Bool, accepts: [String], folder: Bool, give: @escaping ([String]) -> Void) {
        (self.thread, self.several, self.accepts, self.folder, self.give) = (thread, several, PageAccepts(accepts), folder, give)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(folder ? "Choose a folder" : several ? "Choose files" : "Choose a file").type(20, .semibold).tracking(-0.3)
                .accessibilityAddTraits(.isHeader)
            Group {
                if let trouble {
                    Text(trouble).foregroundStyle(Color.failed)
                } else {
                    Text(folder ? "The page gets a copy of all that is in it." : "The page gets a copy of what you pick.").foregroundStyle(Color.text2)
                }
            }
            .type(16)
            .padding(.top, 4)
            .padding(.bottom, 18)
            if let sending {
                HStack(spacing: 12) {
                    ProgressView().tint(Color.text1)
                    Text(sending.of == 1 ? "Sending it to the page…" : "Sending \(sending.done + 1) of \(sending.of) to the page…").type(17, .medium)
                }
                .frame(maxWidth: .infinity, minHeight: 114)
            } else if folder {
                Button("Files") { pickingFiles = true }.buttonStyle(WideButton(white: true))
                    .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.folder]) {
                        if case .success(let url) = $0 { send(folder: url) }
                    }
            } else {
                VStack(spacing: 10) {
                    if let photos = accepts.photos {
                        HStack(spacing: 10) {
                            Button("Photos") { pickingPhotos = true }.buttonStyle(WideButton(white: true))
                                .photosPicker(
                                    isPresented: $pickingPhotos, selection: $picked, maxSelectionCount: several ? 100 : 1,
                                    matching: photos, preferredItemEncoding: .compatible)
                            if hasCamera { Button("Camera") { shoot() }.buttonStyle(WideButton(white: true)) }
                        }
                    }
                    if isCameraOff {
                        Button("Allow the camera in Settings") {
                            if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                        }
                        .buttonStyle(WideButton())
                    }
                    Button("Files") { pickingFiles = true }.buttonStyle(WideButton(white: accepts.photos == nil))
                        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: accepts.types, allowsMultipleSelection: several) {
                            if case .success(let urls) = $0 { send(urls) { try await Files.taken($0) } }
                        }
                }
            }
        }
        .foregroundStyle(Color.text1)
        .padding(.init(top: 28, leading: 20, bottom: 12, trailing: 20))
        .frame(maxHeight: .infinity, alignment: .top)
        .presentationDetents([.height(height), .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color.sheet)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            send(items) { try await Files.taken($0) }
        }
        .fullScreenCover(isPresented: $shooting) {
            CameraPage { photo in
                shooting = false
                if let photo { send([photo]) { try await Files.taken($0) } }
            }
            .ignoresSafeArea()
        }
        .onDisappear { work?.cancel() }
    }

    @ScaledMetric(relativeTo: .body) private var scale = 1.0
    private var height: CGFloat {
        (folder && sending == nil ? 208 : isCameraOff ? 332 : 270) + 60 * (min(scale, 2) - 1)
    }

    private var hasCamera: Bool {
        #if DEBUG
        if model.demo != nil { return accepts.camera }
        #endif
        return accepts.camera && CameraPage.isThere
    }

    private func shoot() {
        #if DEBUG
        if model.demo != nil { return send([DemoLive.photo]) { try await Files.taken($0) } }
        #endif
        Task {
            if await AVCaptureDevice.requestAccess(for: .video) {
                shooting = true
            } else {
                (trouble, isCameraOff) = ("iOS keeps the camera from Feresa.", true)
            }
        }
    }

    private func send<Source: Sendable>(_ sources: [Source], _ take: @escaping (Source) async throws -> Shares.Item) {
        guard !sources.isEmpty else { return }
        works(on: sources.count) {
            var given: [String] = []
            for source in sources {
                let id = try await model.givePageFile(take(source), in: thread)
                try Task.checkCancellation()
                given.append(id)
                sending = (min(given.count, sources.count - 1), sources.count)
            }
            give(given)
        }
    }

    /// One after another, so that there is never a second copy of the whole folder on the phone.
    private func send(folder: URL) {
        works(on: 1, goesOn: true) {
            let lent = folder.startAccessingSecurityScopedResource()
            defer { if lent { folder.stopAccessingSecurityScopedResource() } }
            let entries = try await GivenFolder.read(folder).entries
            if entries.isEmpty {
                (sending, trouble) = (nil, "“\(folder.lastPathComponent)” has no files in it.")
                return
            }
            if begun?.folder != folder { begun = (folder, UUID().uuidString.lowercased(), []) }
            guard let id = begun?.id else { return }
            for (at, entry) in entries.enumerated() where begun?.given.contains(entry.file) != true {
                sending = (at, entries.count)
                _ = try await model.givePageFile(Files.taken(entry.file), in: thread, folder: id, folders: entry.folders)
                try Task.checkCancellation()
                begun?.given.insert(entry.file)
            }
            give([id])
        }
    }

    private func works(on count: Int, goesOn: Bool = false, _ job: @escaping () async throws -> Void) {
        (sending, trouble) = ((0, count), nil)
        work = Task {
            let time = MoreTime()
            // Once the screen locks, iOS soon stops the sending.
            UIApplication.shared.isIdleTimerDisabled = true
            defer {
                UIApplication.shared.isIdleTimerDisabled = false
                time.end()
            }
            do {
                try await job()
            } catch {
                guard !Task.isCancelled else { return }
                let isPart = goesOn && begun?.given.isEmpty == false
                (sending, trouble) = (nil, error.localizedDescription + (isPart ? " Choose the folder again to go on." : ""))
            }
        }
    }
}

/// What a page takes, in iOS's words.
struct PageAccepts {
    let types: [UTType]
    /// Nil when it takes neither photos nor videos.
    let photos: PHPickerFilter?
    /// The camera gives a JPEG.
    let camera: Bool

    init(_ accepts: [String]) {
        let known = accepts.map { one -> UTType? in
            switch one {
            case "image/*": .image
            case "video/*": .movie
            case "audio/*": .audio
            case "text/*": .text
            case _ where one.hasPrefix("."): UTType(filenameExtension: String(one.dropFirst()))
            default: UTType(mimeType: one)
            }
        }
        // One that iOS does not know may be the very one the page is for.
        let types = known.isEmpty || known.contains { $0 == nil || $0?.isDynamic == true } ? [.item] : known.compactMap(\.self)
        let images = types.contains { $0 == .item || $0.conforms(to: .image) }
        let videos = types.contains { $0 == .item || $0.conforms(to: .movie) }
        (self.types, camera) = (types, types.contains { $0 == .item || UTType.jpeg.conforms(to: $0) })
        photos = images && videos ? .any(of: [.images, .videos]) : images ? .images : videos ? .videos : nil
    }
}
