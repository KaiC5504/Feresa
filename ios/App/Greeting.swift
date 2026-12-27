import SwiftUI

/// The middle of an empty page: the logo, and words for the time of day.
struct Greeting: View {
    /// Where the owner's name is kept.
    static let name = "name"
    @AppStorage(Greeting.name) private var name = ""
    @ScaledMetric(relativeTo: .largeTitle) private var size: CGFloat = 34

    var body: some View {
        VStack(spacing: 20) {
            Logo().fill(Color.text1).frame(width: 60, height: 60).accessibilityHidden(true)
            TimelineView(.everyMinute) { now in
                Text(Self.words(at: now.date, to: name))
                    .font(.title(size))
                    .foregroundStyle(Color(hex: 0xc9c8c5))
                    .multilineTextAlignment(.center)
                    .lineLimit(2)
                    .minimumScaleFactor(0.6)
                    .accessibilityAddTraits(.isHeader)
            }
        }
        .padding(.horizontal, 24)
    }

    private static func words(at date: Date, to name: String) -> AttributedString {
        let time = switch Calendar.current.component(.hour, from: date) {
        case 5..<12: "morning"
        case 12..<18: "afternoon"
        default: "evening"
        }
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        var words = AttributedString(name.isEmpty ? "Good \(time)" : "\(time.leading), \(name)")
        words.tracking = -0.8
        // Drawn tight, the last letter would be cut off at its right.
        words[words.index(beforeCharacter: words.endIndex)...].tracking = 2
        return words
    }
}

private extension Font {
    private static let fraunces: CTFontDescriptor? = Bundle.main.url(forResource: "Fraunces", withExtension: "ttf")
        .flatMap { CTFontManagerCreateFontDescriptorsFromURL($0 as CFURL) as? [CTFontDescriptor] }?.first

    /// The font of the PC's page titles.
    static func title(_ size: CGFloat) -> Font {
        guard let fraunces else { return .system(size: size, design: .serif) }
        return Font(CTFontCreateWithFontDescriptor(fraunces, size, nil))
    }
}
