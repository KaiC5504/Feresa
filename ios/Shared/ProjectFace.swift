import SwiftUI
import UIKit

/// The projects' own icons as the PC sent them, in the app group so that the Live card finds them too.
nonisolated enum IconFiles {
    private static let prefix = "icon-"
    // NSCache may be used from any thread.
    nonisolated(unsafe) private static let drawn = NSCache<NSString, UIImage>()

    /// Nil for anything but an id as the PC makes them, which is safe as part of a file's name.
    static func file(_ id: String) -> URL? {
        guard !id.isEmpty, id.utf8.count <= 64, id.allSatisfy({ $0.isASCII && $0.isHexDigit }) else { return nil }
        return Common.file(prefix + id)
    }

    static func has(_ id: String) -> Bool { file(id).map { FileManager.default.fileExists(atPath: $0.path) } ?? false }

    static func image(_ id: String) -> UIImage? {
        if let known = drawn.object(forKey: id as NSString) { return known }
        guard let file = file(id), let image = UIImage(contentsOfFile: file.path) else { return nil }
        drawn.setObject(image, forKey: id as NSString)
        return image
    }

    /// Whether it is an icon and is kept now.
    static func keep(_ data: Data, as id: String) -> Bool {
        guard UIImage(data: data) != nil, let file = file(id) else { return false }
        // The card is drawn on the lock screen too.
        let options: Data.WritingOptions = [.atomic, .completeFileProtectionUntilFirstUserAuthentication]
        return (try? data.write(to: file, options: options)) != nil
    }

    static func removeAll(but kept: Set<String> = []) {
        guard let folder = Common.file(prefix)?.deletingLastPathComponent(),
              let names = try? FileManager.default.contentsOfDirectory(atPath: folder.path) else { return }
        for name in names where name.hasPrefix(prefix) && !kept.contains(String(name.dropFirst(prefix.count))) {
            try? FileManager.default.removeItem(at: folder.appendingPathComponent(name))
        }
        if kept.isEmpty { drawn.removeAllObjects() }
    }

    /// Which of them is whose.
    static var memory: IconMemory {
        get {
            guard let file = Common.file("icons.json"), let data = try? Data(contentsOf: file) else { return IconMemory() }
            return (try? JSONDecoder().decode(IconMemory.self, from: data)) ?? IconMemory()
        }
        set {
            guard let file = Common.file("icons.json"), let data = try? JSONEncoder().encode(newValue) else { return }
            try? data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        }
    }
}

/// How far an agent is through its own list of steps.
nonisolated struct Steps: Codable, Equatable {
    var done: Int
    var steps: Int

    var part: Double { min(Double(done) / Double(max(steps, 1)), 1) }
    var words: String { "\(done) of \(steps) steps done" }
}

/// A project by its own app icon, or by its first letter in a colour of its own.
struct ProjectFace: View {
    let project: String
    let icon: String?
    let size: CGFloat
    var isRound = false

    var body: some View {
        Group {
            if let icon, let image = IconFiles.image(icon) {
                Image(uiImage: image).resizable().interpolation(.high)
            } else {
                Text(project.first.map { $0.uppercased() } ?? "?")
                    .font(.system(size: size * 0.5, weight: .bold))
                    .foregroundStyle(Color(hex: 0x111111))
                    .frame(width: size, height: size)
                    .background(Self.color(of: project))
            }
        }
        .frame(width: size, height: size)
        .clipShape(.rect(cornerRadius: isRound ? size / 2 : size * 0.24, style: isRound ? .circular : .continuous))
        .accessibilityHidden(true)
    }

    private static let colors: [UInt32] = [0xff8fb0, 0x8f9bff, 0xa5dc86, 0x4fc79a, 0xf2b66d, 0x7cc8f2, 0xd69bf0, 0xe8d36a]

    /// The same at every start, which Swift's own hash is not.
    private static func color(of project: String) -> Color {
        let sum = project.unicodeScalars.reduce(UInt32(7)) { ($0 &* 31) &+ $1.value }
        return Color(hex: colors[Int(sum % UInt32(colors.count))])
    }
}

/// A rounded square that begins at the middle of its top, so that a trimmed one fills like a clock.
nonisolated struct Edge: Shape {
    let radius: CGFloat

    func path(in rect: CGRect) -> Path {
        let radius = min(radius, rect.width / 2, rect.height / 2)
        let top = CGPoint(x: rect.midX, y: rect.minY)
        var path = Path()
        path.move(to: top)
        for (corner, end) in [
            (CGPoint(x: rect.maxX, y: rect.minY), CGPoint(x: rect.maxX, y: rect.maxY)),
            (CGPoint(x: rect.maxX, y: rect.maxY), CGPoint(x: rect.minX, y: rect.maxY)),
            (CGPoint(x: rect.minX, y: rect.maxY), CGPoint(x: rect.minX, y: rect.minY)),
            (CGPoint(x: rect.minX, y: rect.minY), top),
        ] {
            path.addArc(tangent1End: corner, tangent2End: end, radius: radius)
        }
        path.closeSubpath()
        return path
    }
}

/// A project at work: its face in a ring that fills with the agent's steps. Nothing in it moves, as it is for the Live card.
struct RingFace: View {
    let project: String
    let icon: String?
    let steps: Steps?
    let size: CGFloat
    var line: CGFloat = 2.5

    var body: some View {
        ProjectFace(project: project, icon: icon, size: size, isRound: true)
            .padding(line + 1.5)
            .overlay {
                Circle().inset(by: line / 2).stroke(Color(hex: 0x3a3a3a), lineWidth: line)
                Circle().inset(by: line / 2)
                    .trim(from: 0, to: steps?.part ?? 0.18)
                    .stroke(Color.frost, style: StrokeStyle(lineWidth: line, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            }
    }
}
