import AVFoundation
import FeresaLink
import SwiftUI
import UniformTypeIdentifiers

/// A video picked for a message.
struct Video: Identifiable {
    enum Source {
        /// A copy of the app's own.
        case file(NewFile)
        /// On the PC since an earlier message, by what it is called there.
        case again(String)
    }

    let id = UUID()
    let source: Source
    let still: Still
    let image: UIImage?

    /// `kept` is the still of one that was in a message before.
    init(_ file: NewFile, still kept: Still? = nil) async {
        let still = if let kept { kept } else { await Still.of(file) }
        self.init(.file(file), still: still)
    }

    init(again name: String, still: Still?) { self.init(.again(name), still: still ?? Still()) }

    private init(_ source: Source, still: Still) {
        self.source = source
        self.still = still
        image = still.jpeg.flatMap(UIImage.init)
    }

    var file: NewFile? { if case .file(let file) = source { file } else { nil } }
    var again: String? { if case .again(let name) = source { name } else { nil } }

    func delete() {
        if let file { try? FileManager.default.removeItem(atPath: file.path) }
    }
}

/// What a video looks like, which stays on the phone when the video has gone to the PC.
nonisolated struct Still: Codable, Sendable {
    var seconds = 0
    /// Nil when nothing in it could be drawn.
    var jpeg: Data?

    /// Nil when nothing is known of it.
    var length: String? {
        guard seconds > 0 || jpeg != nil else { return nil }
        return Duration.seconds(seconds).formatted(.time(pattern: seconds < 3600 ? .minuteSecond : .hourMinuteSecond))
    }

    @concurrent static func of(_ file: NewFile) async -> Still {
        // The copy's own name says nothing of what it is.
        let kind = UTType(filenameExtension: (file.name as NSString).pathExtension)?.preferredMIMEType ?? "video/quicktime"
        let video = AVURLAsset(url: URL(filePath: file.path), options: [AVURLAssetOverrideMIMETypeKey: kind])
        guard let length = try? await video.load(.duration).seconds, length.isFinite else { return Still() }
        let drawing = AVAssetImageGenerator(asset: video)
        drawing.appliesPreferredTrackTransform = true
        drawing.maximumSize = CGSize(width: 640, height: 640)
        // The first moment is often black.
        let at = CMTime(seconds: min(0.5, length / 2), preferredTimescale: 600)
        let image = try? await drawing.image(at: at).image
        return Still(seconds: Int(length.rounded()), jpeg: image.flatMap { UIImage(cgImage: $0).jpegData(compressionQuality: 0.7) })
    }
}

/// The stills of sent videos, by their message and their place in it.
enum Stills {
    private nonisolated static let folder = URL.cachesDirectory.appending(path: "stills")
    private nonisolated static let most = 300
    private static let read = NSCache<NSString, Read>()

    final class Read {
        let still: Still?
        let image: UIImage?

        init(_ still: Still?) {
            self.still = still
            image = still?.jpeg.flatMap(UIImage.init)
        }
    }

    static func keep(_ videos: [Video], for message: String) {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for (at, video) in videos.enumerated() {
            let name = "\(message)-\(at)"
            try? PropertyListEncoder().encode(video.still).write(to: folder.appending(path: name))
            read.setObject(Read(video.still), forKey: name as NSString)
        }
        Task { await tidy() }
    }

    static func of(_ message: String, _ at: Int) -> Read {
        let name = "\(message)-\(at)"
        if let known = read.object(forKey: name as NSString) { return known }
        let data = try? Data(contentsOf: folder.appending(path: name))
        let found = Read(data.flatMap { try? PropertyListDecoder().decode(Still.self, from: $0) })
        read.setObject(found, forKey: name as NSString)
        return found
    }

    static func forget() {
        read.removeAllObjects()
        try? FileManager.default.removeItem(at: folder)
    }

    @concurrent private static func tidy() async {
        let key = URLResourceKey.contentModificationDateKey
        let there = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [key])) ?? []
        guard there.count > most else { return }
        let dated = there.map { ($0, (try? $0.resourceValues(forKeys: [key]).contentModificationDate) ?? .distantPast) }
        for (old, _) in dated.sorted(by: { $0.1 > $1.1 }).dropFirst(most) { try? FileManager.default.removeItem(at: old) }
    }
}

struct VideoTile: View {
    let image: UIImage?
    let length: String?
    var side: CGFloat = 96
    /// How much of it is on the PC; nil when it is not on its way.
    var progress: Double?
    @Environment(\.accessibilityReduceMotion) private var still

    private var radius: CGFloat { side < 90 ? 14 : 16 }

    var body: some View {
        Color.raised
            .overlay { if let image { Image(uiImage: image).resizable().scaledToFill() } }
            .overlay { mark }
            .overlay(alignment: .bottomLeading) {
                if let length {
                    Text(length).type(12, .medium).monospacedDigit().foregroundStyle(Color.text1)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Color.page.opacity(0.8), in: .rect(cornerRadius: 6, style: .continuous))
                        .padding(6)
                }
            }
            .frame(width: side, height: side)
            .clipShape(.rect(cornerRadius: radius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).strokeBorder(Color.hair))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(length.map { "Video, \($0)" } ?? "Video")
            .accessibilityValue(progress.map { "\($0.formatted(.percent.precision(.fractionLength(0)))) sent" } ?? "")
    }

    private var mark: some View {
        ZStack {
            Circle().fill(Color.page.opacity(0.66)).frame(width: 34, height: 34)
            Play().fill(Color.text1).frame(width: 12, height: 14).offset(x: 1.5)
            if let progress {
                Circle().stroke(Color.white.opacity(0.2), lineWidth: 3)
                Circle().trim(from: 0, to: progress)
                    .stroke(Color.frost, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                    .rotationEffect(.degrees(-90))
                    .animation(still ? nil : .linear(duration: 0.25), value: progress)
            }
        }
        .frame(width: 40, height: 40)
    }
}

private nonisolated struct Play: Shape {
    func path(in rect: CGRect) -> Path {
        Path { path in
            path.move(to: rect.origin)
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
            path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY))
            path.closeSubpath()
        }
    }
}

/// The videos of a message in the chat, in lines of three as its pictures are.
struct VideoLines: View {
    let message: String
    let count: Int
    var progress: Double?

    var body: some View {
        VStack(alignment: .trailing, spacing: 6) {
            ForEach(Array(stride(from: 0, to: count, by: 3)), id: \.self) { from in
                HStack(spacing: 6) {
                    ForEach(from..<min(from + 3, count), id: \.self) { at in
                        let read = Stills.of(message, at)
                        VideoTile(image: read.image, length: read.still?.length, progress: progress)
                    }
                }
            }
        }
    }
}

#if DEBUG
extension Still {
    static let demo = {
        let drawn = UIGraphicsImageRenderer(size: CGSize(width: 300, height: 600)).image { canvas in
            UIColor(Color(hex: 0x24384a)).setFill()
            canvas.fill(CGRect(x: 0, y: 0, width: 300, height: 600))
            UIColor.white.withAlphaComponent(0.16).setFill()
            for row in 0..<7 { UIBezierPath(roundedRect: CGRect(x: 24, y: 20 + row * 84, width: 252, height: 64), cornerRadius: 16).fill() }
        }
        return Still(seconds: 24, jpeg: drawn.jpegData(compressionQuality: 0.8))
    }()
}

extension Model {
    /// One that was sent, one on its way and one in the box.
    func showVideos(in thread: String) {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let file = NewFile(path: "", name: "Screen recording.mov", modifiedMs: nil)
        Task {
            let video = await Video(file, still: .demo)
            for message in ["demo-sent", "demo-going"] { Stills.keep([video], for: message) }
            add(Row(
                id: "demo-sent", atMs: now, title: "",
                body: .you(
                    text: "The list jumps when I scroll, see the recording", pictures: 0, pictureIds: [],
                    files: ["C:\\videos\\demo-sent\\Screen recording.mov"], queued: false, given: false, worked: nil)), to: thread)
            waiting[thread] = [WaitingMessage(
                sendId: "demo-going", device: home.devices.first?.id ?? "", threadId: thread, title: "", project: "",
                text: "And here it does it again", pictures: 0, videos: 1, atMs: now, starts: false, canChange: true, refused: nil)]
            files.show(Transfer(
                id: "demo-going", device: home.devices.first?.id ?? "", incoming: false, first: file.name, names: [file.name],
                count: 1, bytes: 38 << 20, moved: 21 << 20, atMs: now, folder: nil, state: .moving, files: [], notes: [], fresh: false,
                chat: thread))
            written[thread] = Written(text: "One more from the laptop", videos: [video])
        }
    }
}
#endif
