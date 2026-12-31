import SwiftUI
import UniformTypeIdentifiers

/// Copies what is shared for the app to send: an extension has neither the memory nor the time to do it itself.
@objc(ShareController)
final class ShareController: UIViewController {
    private var sharing: Sharing?
    private var folder: URL?
    private var items: [Shares.Item] = []
    private var copying: Task<Void, Never>?

    override func viewDidLoad() {
        super.viewDidLoad()
        let given = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        let files = given.filter { !Self.isWords($0) }
        let shared = (files.isEmpty ? given : files).prefix(Shares.most)
        let setup = Shares.setup
        let sharing = Sharing(
            total: shared.count,
            photos: shared.allSatisfy { $0.hasItemConformingToTypeIdentifier(UTType.image.identifier) },
            setup: setup)
        sharing.cancel = { [weak self] in self?.cancel() }
        sharing.done = { [weak self] in self?.finish() }
        if setup == nil { sharing.state = .unpaired }
        self.sharing = sharing
        // A swipe would throw away what is being copied without a word.
        isModalInPresentation = true

        let page = UIHostingController(rootView: ShareView(sharing: sharing))
        addChild(page)
        page.view.frame = view.bounds
        page.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(page.view)
        page.didMove(toParent: self)

        if setup != nil { copying = Task { await copy(Array(shared), sharing) } }
    }

    /// A caption or an address that came along with the files.
    private static func isWords(_ provider: NSItemProvider) -> Bool {
        let types = provider.registeredTypeIdentifiers.compactMap(UTType.init)
        return !types.isEmpty && types.allSatisfy { [.plainText, .utf8PlainText, .url].contains($0) }
    }

    private func copy(_ shared: [NSItemProvider], _ sharing: Sharing) async {
        do {
            let folder = try Shares.begin()
            self.folder = folder
            // One at a time, as what an app hands over may be made in memory first.
            for provider in shared {
                let item = try? await Self.copy(provider, into: folder)
                if Task.isCancelled { return }
                if let item { items.append(item) } else { sharing.unread += 1 }
                sharing.copied += 1
            }
        } catch {
            sharing.unread = sharing.total
        }
        sharing.state = items.isEmpty ? .failed : .ready
        Common.note(.share, "\(items.count) files copied, \(sharing.unread) unreadable", bad: sharing.unread > 0)
    }

    private static func copy(_ provider: NSItemProvider, into folder: URL) async throws -> Shares.Item {
        let types = provider.registeredTypeIdentifiers.compactMap(UTType.init)
        // The first of a kind is the one nothing was lost from. An address is data too, but not the file itself.
        let best = types.first { $0.conforms(to: .image) || $0.conforms(to: .movie) }
            ?? types.first { $0.conforms(to: .data) && !$0.conforms(to: .url) }
        guard let best else {
            let link = try await provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier)
            guard let file = link as? URL ?? (link as? Data).flatMap({ URL(dataRepresentation: $0, relativeTo: nil) }),
                  file.isFileURL else { throw CocoaError(.fileReadUnknown) }
            let opened = file.startAccessingSecurityScopedResource()
            defer { if opened { file.stopAccessingSecurityScopedResource() } }
            return try Shares.keep(file, in: folder)
        }
        return try await withCheckedThrowingContinuation { answer in
            _ = provider.loadFileRepresentation(forTypeIdentifier: best.identifier) { @Sendable file, error in
                // The file is gone when this returns.
                answer.resume(with: Result {
                    guard let file else { throw error ?? CocoaError(.fileReadUnknown) }
                    return try Shares.keep(file, in: folder)
                })
            }
        }
    }

    private func finish() {
        guard let folder, let sharing else { return }
        do {
            try Shares.finish(.init(device: sharing.device?.id, folder: sharing.device.flatMap(sharing.folder), items: items), in: folder)
            if var setup = Shares.setup {
                setup.last = sharing.device?.id
                Shares.setup = setup
            }
            extensionContext?.completeRequest(returningItems: nil)
        } catch {
            Common.note(.share, "the list could not be written: \((error as NSError).code)", bad: true)
            sharing.state = .failed
        }
    }

    private func cancel() {
        copying?.cancel()
        if let folder { try? FileManager.default.removeItem(at: folder) }
        extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
    }
}
