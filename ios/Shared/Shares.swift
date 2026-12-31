import Foundation

/// What was shared to Feresa from other apps, in the app group until the app sends it. Each share is a folder of
/// its own, and is there for the app once its list is.
nonisolated enum Shares {
    /// A copy of a file, by its name in the folder it was copied into.
    struct Item: Codable {
        var file: String
        var name: String
        var modifiedMs: UInt64?
    }

    struct Share: Codable {
        /// Nil is the only one there is.
        var device: String?
        /// On the device; `nil` is its Downloads.
        var folder: String?
        var items: [Item]
    }

    /// What the extension has to know from the app. Only there while the phone is paired.
    struct Setup: Codable, Equatable {
        struct Device: Codable, Equatable, Identifiable {
            var id: String
            var name: String
            var laptop: Bool
            /// Where on it files go; `nil` is its Downloads.
            var folder: String?
            var favourites: [String]?
        }

        var devices: [Device]
        /// The device something was last shared to.
        var last: String?
    }

    /// iOS offers Feresa for up to 100 each of pictures, videos and other files.
    static let most = 300
    private static let list = "list.json"
    private static var all: URL? { Common.file("shares") }
    private static var setupFile: URL? { Common.file("share-setup.json") }

    static var setup: Setup? {
        get { setupFile.flatMap { try? Data(contentsOf: $0) }.flatMap { try? JSONDecoder().decode(Setup.self, from: $0) } }
        set {
            guard let setupFile else { return }
            if let newValue, let data = try? JSONEncoder().encode(newValue) {
                try? data.write(to: setupFile, options: .atomic)
            } else {
                try? FileManager.default.removeItem(at: setupFile)
            }
        }
    }

    static func begin() throws -> URL {
        guard let all else { throw CocoaError(.fileNoSuchFile) }
        let one = all.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: one, withIntermediateDirectories: true)
        return one
    }

    static func finish(_ share: Share, in folder: URL) throws {
        try JSONEncoder().encode(share).write(to: folder.appending(path: list), options: .atomic)
    }

    /// The oldest first. One that was never finished is taken away once nothing can be copying into it any more.
    static func ready() -> [(folder: URL, share: Share)] {
        guard let all, let folders = try? FileManager.default.contentsOfDirectory(
            at: all, includingPropertiesForKeys: [.creationDateKey]) else { return [] }
        func made(_ folder: URL) -> Date { (try? folder.resourceValues(forKeys: [.creationDateKey]))?.creationDate ?? .now }
        return folders.sorted { made($0) < made($1) }.compactMap { folder in
            if let data = try? Data(contentsOf: folder.appending(path: list)),
               let share = try? JSONDecoder().decode(Share.self, from: data) { return (folder, share) }
            if made(folder).timeIntervalSinceNow < -3600 { try? FileManager.default.removeItem(at: folder) }
            return nil
        }
    }

    static func forget() {
        setup = nil
        if let all { try? FileManager.default.removeItem(at: all) }
    }

    /// Copies a file into `folder`. On one volume iOS makes no second copy of what is in it.
    static func keep(_ file: URL, in folder: URL) throws -> Item {
        let values = try file.resourceValues(forKeys: [.isDirectoryKey, .contentModificationDateKey])
        if values.isDirectory == true { throw CocoaError(.fileReadUnsupportedScheme) }
        let kept = UUID().uuidString
        let copy = folder.appending(path: kept)
        try FileManager.default.copyItem(at: file, to: copy)
        // One that can only be read unlocked would stop the sending once the iPhone is locked.
        try? FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: copy.path)
        return Item(
            file: kept, name: file.lastPathComponent,
            modifiedMs: values.contentModificationDate.map { UInt64(max(0, $0.timeIntervalSince1970 * 1000)) })
    }
}

/// A folder of the PC, by its path as the PC writes it.
nonisolated enum PcPath {
    static func name(_ path: String?) -> String {
        guard let path else { return "Downloads" }
        return path.split(whereSeparator: isSeparator).last.map(String.init) ?? path
    }

    /// With the folder it is in, when another of these has the same name.
    static func name(_ path: String?, among others: [String?]) -> String {
        let own = name(path)
        guard let path, let up = up(path), others.contains(where: { $0 != path && name($0) == own }) else { return own }
        return "\(own) in \(name(up))"
    }

    /// Downloads, which is `nil`, the favourites, and the picked one if it is neither.
    static func offered(_ picked: String?, _ favourites: [String]) -> [String?] {
        let known = [nil] + favourites
        return known.contains(picked) ? known : known + [picked]
    }

    static func join(_ path: String, _ folder: String) -> String {
        path.last.map(isSeparator) == true ? path + folder : path + separator(path) + folder
    }

    /// Nil at the top of a drive.
    static func up(_ path: String) -> String? {
        let slash = separator(path)
        let parts = path.split(whereSeparator: isSeparator)
        let share = path.hasPrefix(#"\\"#)
        if parts.count <= (share ? 2 : slash == "/" ? 0 : 1) { return nil }
        let left = parts.dropLast().joined(separator: slash)
        if share { return #"\\"# + left }
        if slash == "/" { return "/" + left }
        return parts.count == 2 ? left + slash : left
    }

    private static func separator(_ path: String) -> String { path.contains("\\") ? "\\" : "/" }
    private static func isSeparator(_ letter: Character) -> Bool { letter == "\\" || letter == "/" }
}
