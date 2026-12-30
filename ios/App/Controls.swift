import SwiftUI

extension Animation {
    /// One bounce, for things that pop or move by themselves.
    static let pop = Animation.spring(response: 0.28, dampingFraction: 0.52)
    /// No bounce, for a list that changes under the reader.
    static let glide = Animation.timingCurve(0.22, 1, 0.36, 1, duration: 0.42)
}

private struct Type: ViewModifier {
    let size: CGFloat
    let weight: Font.Weight
    let design: Font.Design
    @ScaledMetric(relativeTo: .body) private var scale = 1.0

    func body(content: Content) -> some View {
        content.font(.system(size: size * scale, weight: weight, design: design))
    }
}

extension View {
    /// The system font at a size of the design's, which grows with the text size chosen in iOS.
    func type(_ size: CGFloat, _ weight: Font.Weight = .regular, _ design: Font.Design = .default) -> some View {
        modifier(Type(size: size, weight: weight, design: design))
    }
}

extension View {
    /// Copied whole with a press and hold.
    func copies(_ text: @autoclosure @escaping () -> String, radius: CGFloat = 12) -> some View {
        copies(text(), radius: radius) { EmptyView() }
    }

    /// With more that can be done with it below Copy.
    func copies(
        _ text: @autoclosure @escaping () -> String, radius: CGFloat = 12, @ViewBuilder more: () -> some View
    ) -> some View {
        let more = more()
        return contentShape(.contextMenuPreview, .rect(cornerRadius: radius, style: .continuous))
            .contextMenu {
                Button("Copy", menu: .copy) { UIPasteboard.general.string = text() }
                more
            }
    }
}

struct PillButton: ButtonStyle {
    var main = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(16, .medium)
            .foregroundStyle(Color.text1)
            .lineLimit(1)
            .minimumScaleFactor(0.8)
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background {
                Capsule().fill(main ? Color.button : .raised)
                if main { ButtonStars().clipShape(.capsule) }
                Capsule().strokeBorder(main ? .white.opacity(0.2) : Color.hair)
            }
            .contentShape(.capsule)
            .opacity(enabled ? 1 : 0.4)
            .modifier(Squash(pressed: configuration.isPressed))
    }
}

/// A large button for the thumb; the white one is what the owner most likely wants.
struct WideButton: ButtonStyle {
    var white = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(17, .semibold)
            .foregroundStyle(white ? Color.well : .text1)
            .lineLimit(1)
            .minimumScaleFactor(0.7)
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: 52)
            .background(white ? Color.text1 : Color(hex: 0x363636), in: .capsule)
            .contentShape(.capsule)
            .opacity(enabled ? 1 : 0.4)
            .modifier(Squash(pressed: configuration.isPressed))
    }
}

struct Chip<Words: View>: View {
    var on = false
    @ViewBuilder let words: Words

    var body: some View {
        words
            .type(15, .medium)
            .foregroundStyle(on ? Color.well : .text2)
            .lineLimit(1)
            .padding(.horizontal, 14)
            .frame(height: 36)
            .background(on ? Color.text1 : .raised, in: .capsule)
            .overlay(Capsule().strokeBorder(Color.hair))
            // Small to look at, as large to touch as any other button.
            .padding(.vertical, 4)
            .contentShape(.rect)
    }
}

struct ChipButton: ButtonStyle {
    var on = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        Chip(on: on) { configuration.label }
            .opacity(enabled ? 1 : 0.4)
            .modifier(Squash(pressed: configuration.isPressed))
    }
}

/// A line of text that is a button, with nothing around it.
struct QuietButton: ButtonStyle {
    var color = Color.text2
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(15.5)
            .foregroundStyle(color)
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(.rect)
            .opacity(!enabled ? 0.4 : configuration.isPressed ? 0.6 : 1)
    }
}

struct RoundButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(18, .medium)
            .foregroundStyle(Color.text1)
            .frame(width: 44, height: 44)
            .background(Color.composer, in: .circle)
            .overlay(Circle().strokeBorder(Color.hair2))
            .contentShape(.circle)
            .modifier(Squash(pressed: configuration.isPressed))
    }
}

/// A card or row that is pressed as a whole.
struct SurfaceButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .contentShape(.rect)
            .modifier(Squash(pressed: configuration.isPressed, to: 0.98))
    }
}

struct Squash: ViewModifier {
    let pressed: Bool
    var to: CGFloat = 0.95
    @Environment(\.accessibilityReduceMotion) private var still

    func body(content: Content) -> some View {
        content
            .scaleEffect(pressed && !still ? to : 1)
            .animation(pressed ? .easeOut(duration: 0.07) : .pop, value: pressed)
    }
}

struct Switch: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack(spacing: 12) {
                configuration.label.frame(maxWidth: .infinity, alignment: .leading)
                Capsule().fill(configuration.isOn ? Color.text1 : Color(hex: 0x3a3a3a))
                    .frame(width: 52, height: 31)
                    .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                        Circle().fill(configuration.isOn ? Color.page : .text3).frame(width: 25, height: 25).padding(3)
                    }
                    .animation(.pop, value: configuration.isOn)
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
        }
    }
}

struct Surface: ViewModifier {
    var line = Color.hair

    func body(content: Content) -> some View {
        content
            .background {
                RoundedRectangle(cornerRadius: 20, style: .continuous).fill(Color.surface)
                    .shadow(color: .black.opacity(0.35), radius: 9, y: 6)
                RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(line)
            }
    }
}

extension View {
    func surface(line: Color = .hair) -> some View { modifier(Surface(line: line)) }
}

/// How far something is, as a line that fills.
struct MoveBar: View {
    let fraction: Double
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        Capsule().fill(Color.raised)
            .overlay {
                Capsule().fill(Color.frost).scaleEffect(x: min(max(fraction, 0), 1), anchor: .leading)
                    .animation(still ? nil : .linear(duration: 0.3), value: fraction)
            }
            .clipShape(.capsule)
            .frame(height: 4)
            .accessibilityHidden(true)
    }
}

struct SectionTitle: View {
    let text: String

    var body: some View {
        Text(text.uppercased())
            .type(13, .semibold)
            .tracking(0.8)
            .foregroundStyle(Color.text2)
            .accessibilityLabel(text)
            .accessibilityAddTraits(.isHeader)
    }
}

/// How long ago, in as few letters as the PC's sidebar uses.
struct Ago: View {
    let ms: Int64

    var body: some View {
        TimelineView(.everyMinute) { now in
            Text(Self.words(since: ms, now: now.date)).monospacedDigit()
        }
        .fixedSize()
    }

    /// For a sentence.
    static func phrase(since ms: Int64, now: Date) -> String {
        let minutes = Int(now.timeIntervalSince1970 - Double(ms) / 1000) / 60
        return switch minutes {
        case ..<1: "just now"
        case ..<60: "\(minutes) min ago"
        case ..<1440: "\(minutes / 60) h ago"
        case ..<2880: "1 day ago"
        default: "\(minutes / 1440) days ago"
        }
    }

    static func words(since ms: Int64, now: Date) -> String {
        let minutes = Int(now.timeIntervalSince1970 - Double(ms) / 1000) / 60
        return switch minutes {
        case ..<1: "now"
        case ..<60: "\(minutes)m"
        case ..<1440: "\(minutes / 60)h"
        default: "\(minutes / 1440)d"
        }
    }
}

/// How far down a scroll view is.
struct ScrollSeen: Equatable {
    let offset: CGFloat
    let height: CGFloat
    /// The offset at which the content begins.
    let top: CGFloat
    /// The height of the page that nothing covers.
    let room: CGFloat
    /// How much of the content is still further down.
    let below: CGFloat

    init(_ page: ScrollGeometry) {
        offset = page.contentOffset.y
        height = page.contentSize.height
        top = -page.contentInsets.top
        // Already without what the insets cover, unlike the offset, which starts above the content.
        room = page.containerSize.height
        below = height - room - (offset - top)
    }
}
