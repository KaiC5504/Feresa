import SwiftUI

/// Home, Files and Devices under one bar. Each stays as it was left.
struct PlacesPage: View {
    @Environment(Model.self) private var model
    @Environment(\.bar) private var bar
    @Environment(\.accessibilityReduceMotion) private var still
    /// Drawn from its first visit on.
    @State private var visited: Set<Place> = [.home]
    @State private var typing = false

    var body: some View {
        let now = model.place
        ZStack {
            ForEach(Place.allCases, id: \.self) { place in
                if visited.contains(place) || place == now {
                    page(place)
                        .opacity(place == now ? 1 : 0)
                        .offset(x: place == now || still ? 0 : place.isBefore(now) ? -36 : 36)
                        .allowsHitTesting(place == now)
                        .accessibilityHidden(place != now)
                }
            }
        }
        .background(alignment: .top) { Sky().ignoresSafeArea(edges: .top) }
        .background { Color.page.ignoresSafeArea() }
        .overlay {
            // What scrolls melts away behind the bar.
            VStack(spacing: 0) {
                Spacer(minLength: 0)
                LinearGradient(
                    stops: [.init(color: .page.opacity(0), location: 0), .init(color: .page, location: now == .files ? 0.5 : 0.72)],
                    startPoint: .top, endPoint: .bottom
                )
                .frame(height: now == .files ? 150 + FilesPage.sendRoom : 150)
            }
            .ignoresSafeArea()
            .allowsHitTesting(false)
        }
        .overlay { row }
        .knowsKeyboard($typing)
        .toolbar(.hidden, for: .navigationBar)
        .onChange(of: now) { _, now in visited.insert(now) }
    }

    @ViewBuilder private func page(_ place: Place) -> some View {
        switch place {
        case .home: HomePage()
        case .files: FilesPage()
        case .devices: DevicesPage()
        }
    }

    private var row: some View {
        VStack(spacing: Bar.gap) {
            if model.place == .files {
                Button { model.files.isSending = true } label: { Label("Send", icon: .upload, size: 20) }
                    .buttonStyle(WideButton(white: true))
                    .dynamicTypeSize(...DynamicTypeSize.xLarge)
                    .transition(.opacity)
            }
            bottom
        }
        .padding(.horizontal, 16)
        .padding(.bottom, bar.edge)
        .opacity(typing ? 0 : 1)
        .accessibilityHidden(typing)
        .frame(maxHeight: .infinity, alignment: .bottom)
        .ignoresSafeArea(.keyboard)
    }

    private var bottom: some View {
        HStack(alignment: .bottom, spacing: 10) {
            PlaceBar(items: items, current: model.place) { place in
                if place == model.place { model.toTop[place, default: 0] += 1 } else {
                    withAnimation(still ? nil : .timingCurve(0.22, 1, 0.36, 1, duration: 0.3)) { model.place = place }
                }
            }
            Button { model.path.append(.newSession) } label: {
                Icon(.plus, size: 25)
                    .frame(width: Bar.height, height: Bar.height)
                    .contentShape(.circle)
                    .glassEffect(.regular.interactive(), in: .circle)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("New session")
            .dynamicTypeSize(...DynamicTypeSize.xLarge)
        }
    }

    private var items: [BarItem<Place>] {
        [
            BarItem(id: .home, icon: .home, title: "Home", count: model.waits.count),
            BarItem(id: .files, icon: .folder, title: "Files", hasNews: model.files.hasNews),
            BarItem(id: .devices, icon: .devices, title: "Devices"),
        ]
    }
}

private extension Place {
    func isBefore(_ other: Place) -> Bool {
        let all = Self.allCases
        return (all.firstIndex(of: self) ?? 0) < (all.firstIndex(of: other) ?? 0)
    }
}

/// The large title that stays on top of a place.
struct PlaceTitle: View {
    let text: String
    var below: String?
    var hasLogo = false

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 10) {
                if hasLogo { TitleLogo().transition(.scale(scale: 0.6).combined(with: .opacity)) }
                Text(text).type(31, .bold).tracking(-0.9)
                    .contentTransition(.numericText())
                    .accessibilityAddTraits(.isHeader)
            }
            if let below {
                Text(below).type(17).foregroundStyle(Color.text2).contentTransition(.numericText())
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.init(top: 12, leading: 22, bottom: 8, trailing: 22))
        // It stays put above the list, which a larger one leaves too little room.
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
    }
}

private struct TitleLogo: View {
    @ScaledMetric(relativeTo: .body) private var size: CGFloat = 42

    var body: some View {
        Logo().fill(Color.text1)
            .frame(width: size, height: size)
            // The drawing leaves its square empty above and below, which would push the title down.
            .padding(.vertical, -size / 6)
            .accessibilityHidden(true)
    }
}

private struct PlaceList: ViewModifier {
    let place: Place
    @Environment(Model.self) private var model
    @Environment(\.bar) private var bar
    @State private var position = ScrollPosition()

    func body(content: Content) -> some View {
        content
            .scrollPosition($position)
            .scrollIndicators(.hidden)
            .contentMargins(.bottom, Bar.height + Bar.gap * 2 + bar.edge, for: .scrollContent)
            .mask {
                VStack(spacing: 0) {
                    LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: 10)
                    Color.black
                }
                .ignoresSafeArea(edges: .bottom)
            }
            .onChange(of: model.toTop[place]) { withAnimation(.glide) { position.scrollTo(edge: .top) } }
    }
}

extension View {
    /// The scroll view of a place: its end comes up over the bar, and a press on the current place goes to its top.
    func placeList(_ place: Place) -> some View { modifier(PlaceList(place: place)) }

    /// Whether the keyboard is up.
    func knowsKeyboard(_ up: Binding<Bool>) -> some View {
        onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            withAnimation(.glide) { up.wrappedValue = true }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
            withAnimation(.glide) { up.wrappedValue = false }
        }
    }
}
