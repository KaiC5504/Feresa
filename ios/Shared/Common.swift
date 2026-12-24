import Foundation

/// What the app and its extensions share, as files in the app group: the Live card's extension reaches neither the
/// keychain nor the app's own folder.
nonisolated enum Common {
    enum Part: String, CaseIterable {
        case card, notify, share
    }

    struct Line: Codable {
        var atMs: Int64
        var bad: Bool
        var text: String
    }

    static func file(_ name: String) -> URL? {
        #if targetEnvironment(simulator)
        // An unsigned simulator build has no app group either.
        let shared = ProcessInfo.processInfo.environment["SIMULATOR_SHARED_RESOURCES_DIRECTORY"].map {
            URL(filePath: $0).appending(path: "Library/Caches/Feresa")
        }
        if let shared { try? FileManager.default.createDirectory(at: shared, withIntermediateDirectories: true) }
        return shared?.appendingPathComponent(name)
        #else
        return (Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String)
            .flatMap { FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: $0) }?
            .appendingPathComponent(name)
        #endif
    }

    /// Whether the owner lets the app keep a log.
    static var logs: Bool {
        get { !FileManager.default.fileExists(atPath: file("log-off")?.path ?? "") }
        set {
            guard let off = file("log-off") else { return }
            if newValue { try? FileManager.default.removeItem(at: off) } else { try? Data().write(to: off) }
        }
    }

    private static let mostBytes = 64 << 10

    /// Writes a line for the log, which the app takes along when it next runs. Ids, sizes and states only.
    static func note(_ part: Part, _ text: String, bad: Bool = false) {
        guard logs, let file = file(part.rawValue + ".log"),
              var line = try? JSONEncoder().encode(Line(atMs: Int64(Date().timeIntervalSince1970 * 1000), bad: bad, text: text))
        else { return }
        line.append(0x0a)
        let size = (try? file.resourceValues(forKeys: [.fileSizeKey]))?.fileSize ?? 0
        guard size < mostBytes, let handle = try? FileHandle(forWritingTo: file) else {
            try? line.write(to: file)
            return
        }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: line)
    }

    /// The lines of an extension, which are gone from its file after this.
    static func take(_ part: Part) -> [Line] {
        guard let file = file(part.rawValue + ".log"), let taken = self.file(part.rawValue + ".taken") else { return [] }
        func empty() -> [Line] {
            let lines = (try? Data(contentsOf: taken))?.split(separator: 0x0a) ?? []
            try? FileManager.default.removeItem(at: taken)
            return lines.compactMap { try? JSONDecoder().decode(Line.self, from: $0) }
        }
        // iOS can end the app between the move and the removal, and nothing moves onto a file that is there.
        let left = empty()
        // Moved first, so that a line written meanwhile starts a new file.
        guard (try? FileManager.default.moveItem(at: file, to: taken)) != nil else { return left }
        return left + empty()
    }
}
