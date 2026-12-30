import SwiftUI

/// The bar at the bottom as what stands over it has to know it.
nonisolated struct Bar: Equatable {
    static let height: CGFloat = 62
    static let gap: CGFloat = 10
    /// How wide and tall it is while folded, as tall as an empty message box.
    static let button: CGFloat = 56

    var folded = false
    /// The keyboard stands over it.
    var covered = false
    /// How far its lower edge is above the safe area.
    var edge: CGFloat = -10

    var isButton: Bool { folded && !covered }
    /// What it takes at the bottom of a page, up to what may stand right over it.
    var room: CGFloat { folded || covered ? 0 : Self.height + Self.gap }
}

extension EnvironmentValues {
    @Entry var bar = Bar()
}

struct BarItem<ID: Hashable>: Identifiable {
    let id: ID
    let icon: IconName
    let title: String
    var count = 0
    var hasNews = false
}

/// The glass capsule with a page's places, which folds into one round button with the icon of the current one.
struct PlaceBar<ID: Hashable>: View {
    let items: [BarItem<ID>]
    let current: ID
    var folded = false
    /// Over a web page, which can be white.
    var overPage = false
    var unfold: () -> Void = {}
    let pick: (ID) -> Void

    var body: some View {
        GeometryReader { room in
            let at = items.firstIndex { $0.id == current } ?? 0
            let each = max(room.size.width - 8, 0) / CGFloat(max(items.count, 1))
            HStack(spacing: 0) {
                ForEach(items) { item in
                    BarButton(item: item, on: item.id == current, folded: folded) { pick(item.id) }.frame(width: each)
                }
            }
            .background(alignment: .leading) {
                Capsule().fill(.white.opacity(folded ? 0 : 0.14))
                    .frame(width: each)
                    .offset(x: each * CGFloat(at))
            }
            .padding(4)
            // The current icon ends up in the middle of the round button.
            .offset(x: folded ? Bar.button / 2 - 4 - each * (CGFloat(at) + 0.5) : 0)
            .frame(
                width: folded ? Bar.button : room.size.width, height: folded ? Bar.button : Bar.height, alignment: .leading)
            .clipShape(.capsule)
            .accessibilityHidden(folded)
            .allowsHitTesting(!folded)
            .background(Color.composer.opacity(overPage ? 0.78 : 0), in: .capsule)
            .glassEffect(.regular.interactive(), in: .capsule)
            .overlay {
                if folded {
                    Button(action: unfold) { Color.clear.contentShape(.circle) }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Places")
                        .accessibilityValue(items.isEmpty ? "" : items[at].title)
                }
            }
            .frame(maxHeight: .infinity, alignment: .bottom)
        }
        .frame(height: Bar.height)
        // As iOS's own bar, which keeps its size and shows the pressed place large instead.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("bar")
    }
}

private struct BarButton<ID: Hashable>: View {
    let item: BarItem<ID>
    let on: Bool
    let folded: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: 2) {
                Icon(item.icon, size: 22)
                    .overlay(alignment: .topTrailing) { mark.offset(x: 11, y: -5) }
                    .offset(y: folded ? 8 : 0)
                Text(item.title).type(11, .medium).lineLimit(1).opacity(folded ? 0 : 1)
            }
            .foregroundStyle(on ? Color.text1 : Color(hex: 0xb9b9b9))
            .frame(maxWidth: .infinity)
            .frame(height: Bar.height - 8)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .opacity(folded && !on ? 0 : 1)
        .accessibilityLabel(item.title)
        .accessibilityValue(item.count > 0 ? "\(item.count) waiting for you" : item.hasNews ? "New" : "")
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityShowsLargeContentViewer {
            Image(menu: item.icon)
            Text(item.title)
        }
    }

    @ViewBuilder private var mark: some View {
        if item.count > 0 {
            Text(item.count, format: .number)
                .type(11, .bold)
                .monospacedDigit()
                .foregroundStyle(Color.page)
                .padding(.horizontal, 5)
                .frame(minWidth: 17, minHeight: 17)
                .background(Color.moon, in: .capsule)
                .fixedSize()
                .transition(.scale)
        } else if item.hasNews {
            Circle().fill(.white).frame(width: 8, height: 8).offset(x: -3, y: 2).transition(.scale)
        }
    }
}

/// Stands first in the row at the bottom of a session's place, `HStack(alignment: .bottom, spacing: 10)` within
/// `overBar()`: the bar folds into the room this keeps, and takes none while it is unfolded.
struct PlaceButton: View {
    @Environment(\.bar) private var bar

    var body: some View {
        // Gone and not just narrow, so that the row's spacing goes with it.
        if bar.isButton {
            Color.clear.frame(width: Bar.button, height: Bar.button).transition(.identity).accessibilityHidden(true)
        }
    }
}

private struct OverBar: ViewModifier {
    let fades: Bool
    @Environment(\.bar) private var bar

    func body(content: Content) -> some View {
        content
            .padding(.horizontal, 16)
            .padding(.top, 8)
            .padding(.bottom, bar.covered ? 8 : Bar.height + Bar.gap + bar.edge)
            .background {
                if fades {
                    LinearGradient(
                        stops: [.init(color: .page.opacity(0), location: 0), .init(color: .page, location: 0.16)],
                        startPoint: .top, endPoint: .bottom
                    )
                    .ignoresSafeArea()
                }
            }
            // Moved and not laid out anew, so that nothing jumps under a finger that scrolls.
            .offset(y: bar.isButton ? Bar.height + Bar.gap : 0)
    }
}

/// Which way the reader goes, and since where.
private final class Reading {
    var byHand = false
    var turned: CGFloat = 0
    var last: CGFloat = 0
}

private struct FoldsBar: ViewModifier {
    @Binding var folded: Bool
    @State private var reading = Reading()
    @Environment(\.accessibilityReduceMotion) private var still

    private struct At: Equatable {
        let offset: CGFloat
        let below: CGFloat
    }

    func body(content: Content) -> some View {
        content
            .onScrollPhaseChange { _, now in reading.byHand = now != .idle && now != .animating }
            .onScrollGeometryChange(for: At.self) { page in
                let offset = page.contentOffset.y + page.contentInsets.top
                return At(offset: offset, below: page.contentSize.height - page.containerSize.height - offset)
            } action: { _, now in
                let down = now.offset > reading.last
                if down != (reading.last > reading.turned) { reading.turned = reading.last }
                reading.last = now.offset
                if now.below < 8 || now.offset < 8 { return fold(false) }
                guard reading.byHand else { return }
                let gone = now.offset - reading.turned
                if gone > 24 { fold(true) } else if gone < -12 { fold(false) }
            }
    }

    private func fold(_ now: Bool) {
        guard folded != now else { return }
        withAnimation(still ? nil : .glide) { folded = now }
    }
}

extension View {
    /// The row at a page's bottom, in its `safeAreaInset(edge: .bottom, spacing: 0)`. It stands on the bar, comes down
    /// beside it when that folds, and sits on the keyboard when that is up.
    func overBar(fades: Bool = true) -> some View { modifier(OverBar(fades: fades)) }

    /// For a scroll view: down folds the bar, up and either end unfold it.
    func foldsBar(_ folded: Binding<Bool>) -> some View { modifier(FoldsBar(folded: folded)) }
}
