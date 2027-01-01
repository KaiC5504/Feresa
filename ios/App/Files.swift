import FeresaLink
import Photos
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// Files on their way out of Photos or Files, before the library has them.
struct Gathering: Identifiable {
    let id = UUID()
    /// The one they are for.
    let device: String
    let total: Int
    let photos: Bool
    var done = 0

    var title: String {
        switch (photos, total) {
        case (true, 1): "Getting 1 photo ready"
        case (true, _): "Getting \(total) photos ready"
        case (false, 1): "Getting 1 file ready"
        case (false, _): "Getting \(total) files ready"
        }
    }
}

/// Files that go to the devices and come from them, from the app's side.
@Observable final class Files {
    private(set) var transfers: [Transfer] = []
    /// Those of the Files page; a message's videos show in its chat.
    var listed: [Transfer] { transfers.filter { $0.chat == nil } }
    private(set) var gathering: [Gathering] = []
    /// What the owner should know about files that are on no card.
    private(set) var notices: [String] = []
    /// Where files go on each device; one that is not here takes them in its Downloads.
    private var chosen = UserDefaults.standard.dictionary(forKey: "filesFolders") as? [String: String] ?? [:] {
        didSet { UserDefaults.standard.set(chosen, forKey: "filesFolders") }
    }
    /// Picked by a build that knew one device, which is the first now.
    private var chosenBefore = UserDefaults.standard.string(forKey: "filesFolder") {
        didSet { UserDefaults.standard.set(chosenBefore, forKey: "filesFolder") }
    }
    /// The folders the owner starred on each device.
    private var starred = UserDefaults.standard.dictionary(forKey: "filesFavourites") as? [String: [String]] ?? [:] {
        didSet { UserDefaults.standard.set(starred, forKey: "filesFavourites") }
    }
    /// The device files were last sent to.
    var sendsTo = UserDefaults.standard.string(forKey: "filesDevice") {
        didSet { UserDefaults.standard.set(sendsTo, forKey: "filesDevice") }
    }
    /// The Send sheet is up.
    var isSending = false
    private var lookedMs = UserDefaults.standard.object(forKey: "filesLooked") as? Int64 ?? 0

    @ObservationIgnored private let carry = Carry()
    @ObservationIgnored private var tasks: [UUID: Task<Void, Never>] = [:]
    /// Whose files went into Photos, or are going there now.
    @ObservationIgnored private var landing: Set<String> = []
    @ObservationIgnored private var takingShares = false
    /// What the share button knows of the devices.
    @ObservationIgnored private var told: [Shares.Setup.Device]?

    private var model: Model { .shared }
    private nonisolated static let outgoing = FileManager.default.temporaryDirectory.appending(path: "outgoing")
    /// On My iPhone > Feresa in the Files app.
    private static let received = URL.documentsDirectory
    static let mostAtOnce = 2_000

    /// The PC sent something the Files page has not shown yet, or something went wrong.
    var hasNews: Bool {
        !notices.isEmpty || transfers.contains { $0.incoming && $0.state == .done && $0.atMs > lookedMs }
    }

    func folder(on device: String) -> String? {
        chosen[device] ?? (device == model.home.devices.first?.id ? chosenBefore : nil)
    }

    func use(_ folder: String?, on device: String) {
        if device == model.home.devices.first?.id { chosenBefore = nil }
        chosen[device] = folder
        tellShare()
    }

    var target: PairedDevice? { model.device(sendsTo) ?? model.home.devices.first }

    func favourites(on device: String) -> [String] { starred[device] ?? [] }

    func star(_ folder: String, on device: String) {
        var folders = favourites(on: device)
        if let at = folders.firstIndex(of: folder) { folders.remove(at: at) } else { folders.append(folder) }
        starred[device] = folders
        tellShare()
    }

    /// For a folder that the device no longer has.
    func forget(_ folder: String, on device: String) {
        if favourites(on: device).contains(folder) { star(folder, on: device) }
        if self.folder(on: device) == folder { use(nil, on: device) }
    }

    func start(_ phone: Phone) {
        phone.receiveInto(folder: Self.received.path)
        if tasks.isEmpty { try? FileManager.default.removeItem(at: Self.outgoing) }
        changed(phone.transfers())
    }

    func cameToFront() {
        carry.cameToFront()
        looked()
        land()
        carryOn()
        Task { await takeShares() }
    }

    func changed(_ new: [Transfer]) {
        let moved = new.map(\.id) != transfers.map(\.id) || new.map(\.state) != transfers.map(\.state)
        withAnimation(moved && model.isAt(.files) ? .glide : nil) { transfers = new }
        if moved { looked() }
        land()
        carryOn()
    }

    func carryOn() { carry.update(transfers, gathering: gathering) }

    /// Marks what came as seen, if the page that shows it is on screen.
    func looked() {
        guard model.isShowingFiles else { return }
        let newest = transfers.filter { $0.incoming && $0.state == .done }.map(\.atMs).max() ?? 0
        if newest > lookedMs {
            lookedMs = newest
            UserDefaults.standard.set(newest, forKey: "filesLooked")
        }
        Task {
            let center = UNUserNotificationCenter.current()
            let told = await center.deliveredNotifications().filter { $0.request.content.isAboutFiles }
            center.removeDeliveredNotifications(withIdentifiers: told.map(\.request.identifier))
        }
    }

    func dismissNotices() { withAnimation(.glide) { notices = [] } }

    private func tell(_ notice: String) {
        withAnimation(.glide) { if !notices.contains(notice) { notices.append(notice) } }
    }

    func drop(_ transfer: Transfer) {
        model.phone?.dropTransfer(id: transfer.id)
        #if DEBUG
        if model.demo != nil { changed(transfers.filter { $0.id != transfer.id }) }
        #endif
    }

    func clearDone() {
        model.phone?.clearTransfers()
        #if DEBUG
        if model.demo != nil { changed(transfers.filter { $0.state != .done }) }
        #endif
    }

    /// Unpaired. What came stays in the Files app, as it is the owner's.
    func forget() {
        for task in tasks.values { task.cancel() }
        tasks = [:]
        gathering = []
        transfers = []
        notices = []
        chosen = [:]
        chosenBefore = nil
        starred = [:]
        sendsTo = nil
        isSending = false
        landing = []
        carry.stop()
        Shares.forget()
        Stills.forget()
        try? FileManager.default.removeItem(at: Self.outgoing)
    }

    // MARK: Sending

    func videos(of message: String) -> Transfer? { transfers.first { $0.id == message && $0.chat != nil } }

    /// A message's videos are on their way, also with the app off the screen.
    func moves(for thread: String) -> Bool { carry.isOn && transfers.contains { $0.chat == thread && $0.state == .moving } }

    /// Nil when it could not be read.
    static func video(_ item: PhotosPickerItem) async -> Video? {
        let time = MoreTime()
        defer { time.end() }
        guard let taken = try? await item.loadTransferable(type: Original.self)?.item else { return nil }
        let file = outgoing.appending(path: taken.file)
        do {
            try await FilmedPlace.remove(from: file, named: taken.name)
        } catch {
            try? FileManager.default.removeItem(at: file)
            return nil
        }
        return await Video(NewFile(path: file.path, name: taken.name, modifiedMs: taken.modifiedMs))
    }

    func send(_ photos: [PhotosPickerItem], to device: String) {
        let still = photos.allSatisfy { $0.supportedContentTypes.contains { $0.conforms(to: .image) } }
        gather(photos, to: device, photos: still, name: { _ in nil }) { try await Self.taken($0) }
    }

    /// Copies in `outgoing`, for the caller to hand over.
    nonisolated static func taken(_ photo: PhotosPickerItem) async throws -> Shares.Item {
        guard let original = try await photo.loadTransferable(type: Original.self) else { throw CocoaError(.fileReadUnknown) }
        return original.item
    }

    nonisolated static func taken(_ file: URL) async throws -> Shares.Item { try await copy(file) }

    static func path(of item: Shares.Item) -> String { outgoing.appending(path: item.file).path }

    func send(_ files: [URL], to device: String) {
        gather(files, to: device, photos: false, name: \.lastPathComponent) { try await Self.taken($0) }
    }

    func cancel(_ one: Gathering) {
        tasks[one.id]?.cancel()
        tasks[one.id] = nil
        withAnimation(.glide) { gathering.removeAll { $0.id == one.id } }
        carryOn()
    }

    /// Takes copies of the originals, a few at a time as each may have to come from iCloud first, and hands them over.
    private func gather<Source: Sendable>(
        _ sources: [Source], to device: String, photos: Bool, name: @escaping (Source) -> String?,
        _ take: @escaping @Sendable (Source) async throws -> Shares.Item
    ) {
        guard !sources.isEmpty, model.phone != nil || isDemo else { return }
        let one = Gathering(device: device, total: sources.count, photos: photos)
        withAnimation(.glide) { gathering.insert(one, at: 0) }
        carryOn()
        logLine("files", "getting \(sources.count) ready")
        let to = folder(on: device)
        tasks[one.id] = Task {
            let time = MoreTime()
            defer { time.end() }
            var items = [Shares.Item?](repeating: nil, count: sources.count)
            await withTaskGroup(of: (Int, Shares.Item?).self) { group in
                var next = min(3, sources.count)
                for at in 0..<next { group.addTask { (at, try? await take(sources[at])) } }
                for await (at, item) in group {
                    items[at] = item
                    if let shown = gathering.firstIndex(where: { $0.id == one.id }) { gathering[shown].done += 1 }
                    carryOn()
                    guard next < sources.count, !Task.isCancelled else { continue }
                    let at = next
                    next += 1
                    group.addTask { (at, try? await take(sources[at])) }
                }
            }
            let got = items.compactMap(\.self)
            if Task.isCancelled { return Self.discard(got) }
            let unread = zip(sources, items).filter { $0.1 == nil }.map(\.0)
            if !unread.isEmpty { tell(Self.unreadable(unread.map(name), of: sources.count, photos: photos)) }
            if !got.isEmpty {
                do {
                    let id = try await hand(got, to: device, in: to)
                    if Task.isCancelled, let id { model.phone?.dropTransfer(id: id) }
                } catch {
                    Self.discard(got)
                    if !Task.isCancelled { tell(error.localizedDescription) }
                }
            }
            if Task.isCancelled { return }
            tasks[one.id] = nil
            withAnimation(.glide) { gathering.removeAll { $0.id == one.id } }
            carryOn()
        }
    }

    /// Gives the library the copies in `outgoing`; the same `id` again sends nothing twice.
    @discardableResult
    private func hand(_ items: [Shares.Item], to device: String?, in folder: String?, id: String? = nil) async throws -> String? {
        #if DEBUG
        if isDemo {
            show(items, to: device, in: folder)
            return nil
        }
        #endif
        guard let phone = model.phone else { throw PhoneError.NotPaired }
        let files = items.map {
            NewFile(path: Self.outgoing.appending(path: $0.file).path, name: $0.name, modifiedMs: $0.modifiedMs)
        }
        let sent = try await phone.sendFiles(device: device, files: files, folder: folder, id: id)
        logLine("files", "\(sent): handed over \(files.count)")
        return sent
    }

    nonisolated static func discard(_ items: [Shares.Item]) {
        for item in items { try? FileManager.default.removeItem(at: outgoing.appending(path: item.file)) }
    }

    private static func unreadable(_ names: [String?], of total: Int, photos: Bool) -> String {
        let named = names.compactMap(\.self)
        let what = if !named.isEmpty {
            named.prefix(3).joined(separator: ", ") + (named.count > 3 ? " and \(named.count - 3) more" : "")
        } else {
            total == 1 ? (photos ? "The photo" : "The video") : "\(names.count) of \(total) \(photos ? "photos" : "photos and videos")"
        }
        return "\(what) could not be read, so \(names.count == 1 ? "it was" : "they were") not sent."
    }

    /// The Files app only lends a file, and one in iCloud comes down while this waits.
    @concurrent private nonisolated static func copy(_ file: URL) async throws -> Shares.Item {
        let lent = file.startAccessingSecurityScopedResource()
        defer { if lent { file.stopAccessingSecurityScopedResource() } }
        var refused: NSError?
        var kept: Result<Shares.Item, Error> = .failure(CocoaError(.fileReadUnknown))
        NSFileCoordinator().coordinate(readingItemAt: file, error: &refused) { there in
            kept = Result { try takeOut(there) }
        }
        if let refused { throw refused }
        return try kept.get()
    }

    fileprivate nonisolated static func takeOut(_ file: URL) throws -> Shares.Item {
        try FileManager.default.createDirectory(at: outgoing, withIntermediateDirectories: true)
        return try Shares.keep(file, in: outgoing)
    }

    // MARK: The share button

    func tellShare() {
        guard model.paired else {
            told = nil
            return Shares.setup = nil
        }
        let devices = model.home.devices.map {
            Shares.Setup.Device(id: $0.id, name: $0.name, laptop: $0.laptop, folder: folder(on: $0.id), favourites: favourites(on: $0.id))
        }
        if devices == told { return }
        told = devices
        Shares.setup = .init(devices: devices, last: Shares.setup?.last)
    }

    func takeShares() async {
        guard model.paired, model.phone != nil || isDemo, !takingShares else { return }
        takingShares = true
        defer { takingShares = false }
        for (folder, share) in Shares.ready() {
            if let device = share.device, model.device(device) == nil {
                try? FileManager.default.removeItem(at: folder)
                tell("What you shared was for a device that is no longer paired, so it was not sent.")
                continue
            }
            do {
                // The share stays whole until the library has it, as iOS may end the app at any moment.
                let copies = try await Self.copies(share.items, in: folder)
                do {
                    try await hand(copies, to: share.device, in: share.folder, id: folder.lastPathComponent)
                } catch {
                    Self.discard(copies)
                    throw error
                }
                try? FileManager.default.removeItem(at: folder)
            } catch {
                tell("What you shared is not sent yet. Feresa tries again when you next open it. \(error.localizedDescription)")
                logLine("files", "a share of \(share.items.count) was not taken", .warn)
            }
        }
    }

    @concurrent private nonisolated static func copies(_ items: [Shares.Item], in folder: URL) async throws -> [Shares.Item] {
        var copies: [Shares.Item] = []
        do {
            for item in items {
                var copy = try takeOut(folder.appending(path: item.file))
                (copy.name, copy.modifiedMs) = (item.name, item.modifiedMs)
                copies.append(copy)
            }
        } catch {
            discard(copies)
            throw error
        }
        return copies
    }

    // MARK: Landing

    /// What came and is still in its folder; the owner can delete or move it in the Files app.
    func here(_ transfer: Transfer) -> [URL] {
        transfer.files.map { Self.received.appending(path: $0) }.filter { FileManager.default.fileExists(atPath: $0.path) }
    }

    func gone() { tell("Those files are no longer in Feresa's folder in the Files app.") }

    private func land() {
        guard model.phone != nil || isDemo else { return }
        for transfer in transfers where transfer.fresh && !landing.contains(transfer.id) {
            let pictures = here(transfer).filter(\.isPicture)
            if pictures.isEmpty {
                model.phone?.tookIn(id: transfer.id)
                continue
            }
            // iOS can only ask on screen.
            if PHPhotoLibrary.authorizationStatus(for: .addOnly) == .notDetermined, !model.isInFront { continue }
            // For good: news from before `tookIn` may still be on its way, and would add them again.
            landing.insert(transfer.id)
            Task {
                let time = MoreTime()
                defer { time.end() }
                await toPhotos(pictures, transfer.id)
                model.phone?.tookIn(id: transfer.id)
            }
        }
    }

    private func toPhotos(_ pictures: [URL], _ id: String) async {
        let allowed = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
        guard allowed == .authorized || allowed == .limited else {
            logLine("files", "\(id): not into Photos, which is not allowed")
            let told = "filesPhotosTold"
            if !UserDefaults.standard.bool(forKey: told) {
                UserDefaults.standard.set(true, forKey: told)
                tell("Feresa may not add to Photos, so pictures that come are only in the Files app, in On My iPhone, Feresa.")
            }
            return
        }
        let refused = await Self.save(pictures)
        logLine("files", "\(id): \(pictures.count - refused) into Photos, \(refused) not", refused > 0 ? .warn : .info)
        if refused > 0 {
            tell("Photos would not take \(refused == 1 ? "one picture" : "\(refused) pictures"). Everything is in the Files app, in On My iPhone, Feresa.")
        }
    }

    /// How many Photos would not take.
    @concurrent private nonisolated static func save(_ pictures: [URL]) async -> Int {
        if await add(pictures) { return 0 }
        // One of a kind that Photos does not know keeps all of them out.
        var refused = 0
        for picture in pictures where !(await add([picture])) { refused += 1 }
        return refused
    }

    private nonisolated static func add(_ pictures: [URL]) async -> Bool {
        do {
            try await PHPhotoLibrary.shared().performChanges { @Sendable in
                for picture in pictures {
                    let options = PHAssetResourceCreationOptions()
                    options.originalFilename = picture.lastPathComponent
                    PHAssetCreationRequest.forAsset().addResource(
                        with: picture.isMovie ? .video : .photo, fileURL: picture, options: options)
                }
            }
            return true
        } catch {
            return false
        }
    }

    // MARK: A device's folders

    func folders(_ path: String?, on device: String) async throws -> PcFolders {
        #if DEBUG
        if var folders = model.demo?.folders {
            if path == Self.demoGone { throw PhoneError.NotFound }
            folders.path = path ?? folders.path
            return folders
        }
        #endif
        guard let phone = model.phone else { throw PhoneError.NotPaired }
        return try await phone.folders(device: device, path: path)
    }

    #if DEBUG
    private var isDemo: Bool { model.demo != nil }

    static let demoGone = #"D:\Old builds"#

    func show(_ demo: Demo) {
        transfers = demo.transfers
        guard let first = demo.home.devices.first, starred.isEmpty else { return }
        starred = [first.id: [#"C:\Users\Sam\Documents\Invoices"#, #"D:\Work\Screens"#, Self.demoGone]]
    }

    func demoPick(_ folder: String) { chosen = model.home.devices.first.map { [$0.id: folder] } ?? [:] }
    func showNothing() { transfers = [] }
    func show(_ transfer: Transfer) { transfers.append(transfer) }

    /// A picture that just came from the PC.
    func showLanded() {
        let picture = UIGraphicsImageRenderer(size: CGSize(width: 600, height: 800)).pngData { canvas in
            UIColor(Color(hex: 0x24384a)).setFill()
            canvas.fill(CGRect(x: 0, y: 0, width: 600, height: 800))
            UIColor.white.setFill()
            UIBezierPath(ovalIn: CGRect(x: 200, y: 180, width: 200, height: 200)).fill()
        }
        let name = "Lighthouse.png"
        try? picture.write(to: Self.received.appending(path: name))
        changed([made([name], bytes: UInt64(picture.count), incoming: true)])
    }

    private func show(_ items: [Shares.Item], to device: String?, in folder: String?) {
        let sizes = items.map { (try? Data(contentsOf: Self.outgoing.appending(path: $0.file)))?.count ?? 0 }
        changed([made(items.map(\.name), bytes: UInt64(sizes.reduce(0, +)), incoming: false, on: device, in: folder)] + transfers)
    }

    private func made(_ names: [String], bytes: UInt64, incoming: Bool, on device: String? = nil, in folder: String? = nil) -> Transfer {
        Transfer(
            id: UUID().uuidString, device: device ?? model.home.devices.first?.id ?? "", incoming: incoming, first: names.first ?? "", names: names, count: UInt32(names.count), bytes: bytes,
            moved: bytes, atMs: Int64(Date().timeIntervalSince1970 * 1000), folder: folder, state: .done,
            files: incoming ? names : [], notes: [], fresh: incoming)
    }
    #else
    private let isDemo = false
    #endif
}

/// Keeps iOS from pausing the app halfway through something short. Once iOS wants the time back it has to
/// end, or iOS closes the app instead of pausing it.
final class MoreTime {
    private var id = UIBackgroundTaskIdentifier.invalid

    init() { id = UIApplication.shared.beginBackgroundTask { [weak self] in self?.end() } }

    func end() {
        if id != .invalid { UIApplication.shared.endBackgroundTask(id) }
        id = .invalid
    }
}

/// A photo or a video as it was taken, as a file from start to end: a long video does not fit in memory.
private nonisolated struct Original: Transferable {
    let item: Shares.Item

    static var transferRepresentation: some TransferRepresentation {
        // First, so that a Live Photo is its photo and not its clip.
        FileRepresentation(importedContentType: .image) { Original(item: try Files.takeOut($0.file)) }
        FileRepresentation(importedContentType: .movie) { Original(item: try Files.takeOut($0.file)) }
    }
}

private nonisolated extension URL {
    var isMovie: Bool { UTType(filenameExtension: pathExtension)?.conforms(to: .movie) == true }
    var isPicture: Bool { isMovie || UTType(filenameExtension: pathExtension)?.conforms(to: .image) == true }
}

extension Transfer {
    /// Not over yet.
    var isOpen: Bool { state == .waiting || state == .moving }
    var progress: Double { bytes == 0 ? 0 : Double(moved) / Double(bytes) }
    var title: String { count > 1 ? "\(first) and \(count - 1) more" : first }
}

extension UNNotificationContent {
    /// The PC has files for this phone.
    var isAboutFiles: Bool { userInfo["files"] as? Bool == true }
}

nonisolated enum FileSize {
    /// "9 of 14 MB"
    static func part(_ moved: UInt64, of bytes: UInt64) -> String {
        let units: [(name: String, size: Double, places: Int)] = [("KB", 1024, 0), ("MB", 1_048_576, 0), ("GB", 1_073_741_824, 1)]
        let unit = units.last { Double(bytes) >= $0.size } ?? units[0]
        func words(_ count: UInt64) -> String {
            (Double(count) / unit.size).formatted(.number.precision(.fractionLength(unit.places)))
        }
        return bytes < 1024 ? "\(moved) of \(bytes) bytes" : "\(words(moved)) of \(words(bytes)) \(unit.name)"
    }
}
