import AVFoundation
import UniformTypeIdentifiers

nonisolated enum FilmedPlace {
    /// Takes where a video was filmed out of its file, as drawing a photo anew does, without encoding it again. One
    /// that can't be written without it fails, and stays as it was. `name` says what the file is.
    @concurrent static func remove(from file: URL, named name: String) async throws {
        let kind = UTType(filenameExtension: (name as NSString).pathExtension) ?? .quickTimeMovie
        let video = AVURLAsset(url: file, options: [AVURLAssetOverrideMIMETypeKey: kind.preferredMIMEType ?? "video/quicktime"])
        guard let export = AVAssetExportSession(asset: video, presetName: AVAssetExportPresetPassthrough) else {
            throw CocoaError(.fileReadCorruptFile)
        }
        export.metadataItemFilter = .forSharing()
        let type = AVFileType(kind.identifier)
        let bare = file.appendingPathExtension("bare")
        defer { try? FileManager.default.removeItem(at: bare) }
        try await export.export(to: bare, as: export.supportedFileTypes.contains(type) ? type : .mov)
        _ = try FileManager.default.replaceItemAt(file, withItemAt: bare)
    }
}
