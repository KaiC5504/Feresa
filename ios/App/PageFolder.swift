import Foundation

/// A folder of the phone's that a page gets.
nonisolated struct GivenFolder: Sendable {
    struct Entry: Sendable {
        let file: URL
        /// Those it lies in, from the given one on.
        let folders: [String]
    }

    let entries: [Entry]

    /// The caller holds iOS's leave to read the folder. Files in iCloud are listed without being fetched.
    @concurrent static func read(_ folder: URL) async throws -> GivenFolder {
        var refused: NSError?
        var found: Result<[Entry], Error> = .failure(CocoaError(.fileReadUnknown))
        NSFileCoordinator().coordinate(readingItemAt: folder, options: .immediatelyAvailableMetadataOnly, error: &refused) { there in
            found = Result { try list(there, named: folder.lastPathComponent) }
        }
        if let refused { throw refused }
        return GivenFolder(entries: try found.get())
    }

    private static func list(_ folder: URL, named name: String) throws -> [Entry] {
        var trouble: Error?
        let every = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: [.isRegularFileKey]) { _, error in
            trouble = error
            return false
        }
        guard let every else { throw CocoaError(.fileReadUnknown) }
        var entries: [Entry] = []
        while let file = every.nextObject() as? URL {
            guard file.lastPathComponent != ".DS_Store", try file.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else { continue }
            entries.append(Entry(file: file, folders: [name] + file.pathComponents.suffix(every.level).dropLast()))
        }
        if let trouble { throw trouble }
        return entries
    }
}
