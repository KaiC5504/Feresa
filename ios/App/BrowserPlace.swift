import FeresaLink
import SwiftUI

/// The session's web pages, as they look on the PC when laid out as wide as this phone.
struct BrowserPlace: View {
    let thread: String
    @Binding var barFolded: Bool
    @Environment(Model.self) private var model
    @Environment(\.bar) private var bar
    @Environment(\.displayScale) private var displayScale
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var live = PageLive()
    /// The page asked for; until one is, the one in front on the PC.
    @State private var chosen: String?
    @State private var room = CGSize.zero
    @State private var measured: CGSize?
    @State private var looked: Spot?
    @State private var typing = false
    @State private var editing = false
    /// What is typed goes to a page of its own.
    @State private var isNew = false
    @State private var address = ""
    @State private var list = false
    @State private var opening = false
    @State private var trouble: String?
    @State private var nudged = 0
    @State private var taps = 0

    private struct Spot: Equatable {
        let page: String?
        let room: CGSize
    }

    private var view: PagesView? { model.pages.flatMap { $0.threadId == thread ? $0 : nil } }
    private var tabs: [PageTab] { view?.pages?.tabs ?? [] }
    private var tab: PageTab? { tabs.first { $0.id == view?.pages?.shown } }
    private var away: Bool { model.isAway(thread) }
    private var closed: Bool { view?.pages?.window == false }
    private var claudeIsHere: Bool { tab.map { $0.claude != nil && !$0.taken } ?? false }

    /// A page is not laid out anew for the keyboard of the address or of what it asks.
    private var keepsRoom: Bool { editing || asks != nil }
    private var isCovered: Bool { model.lock.covers || model.asking != nil }
    private var asks: PageAsk? { away || claudeIsHere || closed ? nil : tab?.ask }

    var body: some View {
        ZStack(alignment: .top) {
            colours
            page
                .onGeometryChange(for: CGSize.self) { $0.size } action: { measured = $0 }
                .onChange(of: keepsRoom ? nil : measured) { _, new in if let new { room = new } }
                .padding(.bottom, below)
                .background(alignment: .bottomLeading) { pageTyping }
            // The clock is white whatever the page.
            GeometryReader { room in
                LinearGradient(
                    stops: [.init(color: .black.opacity(0.6), location: 0), .init(color: .black.opacity(0.5), location: 0.7), .init(color: .clear, location: 1)],
                    startPoint: .top, endPoint: .bottom
                )
                .frame(height: room.safeAreaInsets.top)
                .offset(y: -room.safeAreaInsets.top)
            }
            .opacity(tab == nil || closed ? 0 : 1)
            .allowsHitTesting(false)
            VStack(spacing: 8) {
                if let tab, tab.claude != nil, !closed {
                    ClaudeHere(tab: tab, nudged: nudged, away: away) { act(tab.taken ? .giveBack : .takeOver) }
                        .transition(.move(edge: .top).combined(with: .opacity))
                }
                note
            }
            .padding(.top, 6)
            .animation(still ? nil : .glide, value: tab?.claude == nil)
        }
        .overlay(alignment: .bottom) { if !closed, view?.pages != nil { row.overBar(fades: tab == nil) } }
        .sheet(isPresented: $list) {
            PagesSheet(tabs: tabs, shown: tab?.id, pick: { chosen = $0 }, close: { live.send(.close, to: $0) }, new: { edit(new: true) })
        }
        .pageAsks(asks, covered: isCovered, in: thread, pc: model.pc(of: thread)) { ask, reply in
            guard let page = tab?.id else { return true }
            guard let why = await model.use(page, of: thread, .answer(ask: ask.id, reply: reply)) else { return true }
            withAnimation(.glide) { trouble = why }
            return false
        }
        // iOS shows no question while a sheet is open.
        .onChange(of: asks?.id) { _, id in if id != nil { list = false } }
        .task(id: Spot(page: chosen, room: room)) { await look() }
        .onAppear { live.start(model, thread: thread) }
        .onDisappear {
            // Asked for again on the way back from what covers it.
            looked = nil
            model.turnAway(from: thread, terminals: false)
        }
        // It would stand over the cover, and over what waits.
        .onChange(of: isCovered) { _, covered in if covered { list = false } }
        .onChange(of: model.pagePicture, initial: true) { _, new in live.take(new) }
        .onChange(of: tab?.id, initial: true) { _, id in
            live.turn(to: id)
            if editing, !isNew { editing = false }
            // A tap can open another page, and one that is closed gives way to the next.
            if chosen != nil, let id { chosen = id }
        }
        .onChange(of: tabs.map(\.id)) { _, ids in if let chosen, !ids.contains(chosen), !opening { self.chosen = view?.pages?.shown } }
        .onChange(of: claudeIsHere ? nil : tab?.field) { _, field in typing = field != nil && !editing }
        .task(id: trouble ?? live.trouble) {
            guard trouble ?? live.trouble != nil else { return }
            do { try await Task.sleep(for: .seconds(6)) } catch { return }
            withAnimation(.glide) { (trouble, live.trouble) = (nil, nil) }
        }
        .onChange(of: view?.pages != nil, initial: true) { _, known in if known { openAsked() } }
    }

    // MARK: The page

    @ViewBuilder private var page: some View {
        if closed {
            LiveEmpty(
                icon: .desktop, title: "Feresa's window is closed",
                words: "Open Feresa on \(model.pc(of: thread)) to see its pages. The rest works without it.") { EmptyView() }
        } else if let tab {
            PageCanvas(
                live: live, shown: live.photo, blocked: claudeIsHere || away,
                canBack: tab.canBack, canForward: tab.canForward, name: tab.title, act: act,
                nudge: { nudged += 1 }
            )
            .opacity(away ? 0.5 : 1)
            .overlay {
                if let why = tab.trouble {
                    VStack(spacing: 16) {
                        Text(why).type(17).foregroundStyle(Color.text1).multilineTextAlignment(.center)
                        Button("Try again") { act(.reload) }.buttonStyle(PillButton()).frame(maxWidth: 200)
                    }
                    .padding(32)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color.page)
                } else if live.photo == nil {
                    Waiting(words: nil)
                }
            }
        } else if view?.pages != nil {
            nothing
        } else {
            Waiting(words: view?.trouble?.localizedDescription ?? (away ? "Can't reach \(model.pc(of: thread))." : nil))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var nothing: some View {
        LiveEmpty(
            icon: .globe, title: "No page open", words: "Type an address below, and it opens on \(model.pc(of: thread)) at this phone's size."
        ) {
            VStack(spacing: 10) {
                ForEach(LiveLook.served[thread] ?? [], id: \.self) { url in
                    Button("Open \(Address.short(url))") { open(url) }.buttonStyle(PillButton(main: true)).disabled(opening)
                }
            }
        }
    }

    /// The page's own colours go on to the edges of the screen.
    private var colours: some View {
        VStack(spacing: 0) {
            Color(live.photo?.top ?? UIColor(Color.page))
            Color(live.photo?.bottom ?? UIColor(Color.page))
        }
        .opacity(tab == nil || tab?.trouble != nil || closed ? 0 : away ? 0.5 : 1)
        .background(Color.page)
        .ignoresSafeArea()
        .animation(.easeOut(duration: 0.2), value: live.photo?.top)
    }

    private var below: CGFloat {
        guard !closed else { return bar.room }
        // The same with the bar unfolded over it and before the PC has answered, as the page would otherwise be laid
        // out anew.
        return bar.covered ? Bar.button + 16 : Bar.button + 8 + bar.edge
    }

    @ViewBuilder private var note: some View {
        let known = view?.pages != nil
        if let words = trouble ?? live.trouble ?? (away && known ? "Can't reach \(model.pc(of: thread)). This is how it was." : nil) {
            LiveNote(words: words).transition(.opacity)
        }
    }

    private func look() async {
        guard room.width > 0, room.height > 0 else { return }
        let now = Spot(page: chosen, room: room)
        guard now != looked else { return }
        // The keyboard and the bar move for a while, and what has just opened is measured before it has its place.
        let settles = looked.map { $0.page == chosen } ?? false
        do { try await Task.sleep(for: .milliseconds(settles ? 250 : 50)) } catch { return }
        looked = now
        model.turn(to: .page(
            threadId: thread, pageId: chosen, width: UInt32(room.width), height: UInt32(room.height), scale: Float(displayScale)))
    }

    private func act(_ act: PageAct) {
        guard let tab, !away else { return }
        if barFolded == false { withAnimation(still ? nil : .glide) { barFolded = true } }
        // Put away by hand, the keyboard comes back with a tap on the field, which the page does not tell of again.
        if case .tap = act {
            taps += 1
            if tab.field != nil { typing = true }
        }
        live.send(act, to: tab.id)
    }

    private var pageTyping: some View {
        DirectTyping(
            kind: TypingKind(tab?.field), active: $typing, turn: taps, typed: { act(.type(text: $0)) },
            delete: { act(.press(key: .backspace)) }, enter: { act(.press(key: .enter)) }
        )
        .frame(width: 1, height: 1)
    }

    // MARK: The row at the bottom

    private var row: some View {
        HStack(alignment: .bottom, spacing: 10) {
            PlaceButton()
            addressField
            if editing {
                round("Cancel", icon: .close) {
                    editing = false
                    isNew = false
                }
            } else if typing {
                round("Hide the keyboard", icon: .chevronDown) { typing = false }
            } else if !tabs.isEmpty {
                Button { list = true } label: {
                    Text(tabs.count, format: .number)
                        .type(14, .semibold)
                        .monospacedDigit()
                        .foregroundStyle(Color.text1)
                        .frame(width: 24, height: 24)
                        .overlay { RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(Color.text1, lineWidth: 2) }
                        .frame(width: Bar.button, height: Bar.button)
                        .overPage(.circle)
                        .contentShape(.circle)
                }
                .buttonStyle(.plain)
                .dynamicTypeSize(...DynamicTypeSize.xLarge)
                .accessibilityLabel("Pages")
                .accessibilityValue("\(tabs.count) open")
            }
        }
        .disabled(away)
        .keepsKeyboard()
    }

    private func round(_ label: String, icon: IconName, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Icon(icon, size: 22)
                .foregroundStyle(Color.text1)
                .frame(width: Bar.button, height: Bar.button)
                .overPage(.circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private var addressField: some View {
        HStack(spacing: 4) {
            if editing || tab == nil {
                CodeField(
                    text: $address, active: $editing, prompt: "Address or search",
                    kind: .init(keyboard: .webSearch, enter: .go), mono: false, picksAll: true, enter: go
                )
                .frame(height: Bar.button)
                if opening { ProgressView().tint(Color.text2).frame(width: 44, height: 44) }
            } else {
                Button { edit(new: false) } label: {
                    Text(tab.map { Address.short($0.url) } ?? "")
                        .type(17)
                        .foregroundStyle(Color.text1)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, minHeight: Bar.button, alignment: .leading)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Address")
                .accessibilityValue(tab.map { Address.short($0.url) } ?? "")
                .accessibilityHint("Goes to another one")
                if opening || tab?.loading == true {
                    ProgressView().tint(Color.text1).frame(width: 44, height: 44).accessibilityLabel("Loading")
                } else {
                    Button { act(.reload) } label: {
                        Icon(.reload, size: 20).foregroundStyle(Color.text1).frame(width: 44, height: 44).contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .disabled(claudeIsHere)
                    .opacity(claudeIsHere ? 0.4 : 1)
                    .accessibilityLabel("Reload")
                }
            }
        }
        .padding(.leading, 20)
        .padding(.trailing, 6)
        .overPage(.capsule)
    }

    private func edit(new: Bool) {
        if !new, claudeIsHere { return nudged += 1 }
        isNew = new
        address = new ? "" : tab?.url ?? ""
        editing = true
    }

    private func go() {
        guard let url = Address.read(address) else { return }
        editing = false
        if isNew || tab == nil { open(url) } else { act(.go(url: url)) }
        isNew = false
        address = ""
    }

    private func open(_ url: String) {
        guard !opening else { return }
        opening = true
        Task {
            do {
                chosen = try await model.openPage(url, in: thread)
                trouble = nil
            } catch {
                withAnimation(.glide) { trouble = error.localizedDescription }
            }
            opening = false
        }
    }

    /// What the terminal's "Open page" asked for, which may be open already.
    private func openAsked() {
        guard let url = LiveLook.toOpen.removeValue(forKey: thread), !closed else { return }
        if let there = tabs.first(where: { Address.same($0.url, url) }) { chosen = there.id } else { open(url) }
    }
}

extension View {
    /// Glass that is as easy to read over a white page as over a dark one.
    func overPage(_ shape: some Shape) -> some View {
        background(Color.composer.opacity(0.78), in: shape).glassEffect(.regular.interactive(), in: shape)
    }
}

extension TypingKind {
    init(_ field: PageField?) {
        self = switch field {
        case .secret: .init(secret: true, enter: .go)
        case .number: .init(keyboard: .numbersAndPunctuation)
        case .email: .init(keyboard: .emailAddress)
        case .url: .init(keyboard: .URL, enter: .go)
        case .search: .init(enter: .search)
        case .lines, .text: .init(prose: true)
        case nil: .init()
        }
    }
}

/// Who has the page, Claude or the owner, and the way to change that.
private struct ClaudeHere: View {
    let tab: PageTab
    let nudged: Int
    let away: Bool
    let change: () -> Void
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        HStack(spacing: 9) {
            if tab.taken {
                Icon(.phone, size: 18).foregroundStyle(Color.text1)
            } else {
                Icon(.pick, size: 18).foregroundStyle(Color.claude)
            }
            Text(words).type(15, .medium).foregroundStyle(Color.text1).lineLimit(1)
            Button(action: change) {
                Text(tab.taken ? "Give back" : "Take over")
                    .type(15, .semibold)
                    .foregroundStyle(Color.page)
                    .lineLimit(1)
                    .fixedSize()
                    .padding(.horizontal, 13)
                    .frame(height: 32)
                    .background(Color.text1, in: .capsule)
                    .padding(6)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .padding(-0.5)
            .disabled(away)
        }
        .padding(.leading, 14)
        .frame(minHeight: 44)
        .overPage(.capsule)
        .padding(.horizontal, 16)
        .phaseAnimator([0, -7, 6, -3, 0] as [CGFloat], trigger: nudged) { pill, x in
            pill.offset(x: still ? 0 : x).opacity(still && x != 0 ? 0.7 : 1)
        } animation: { _ in .easeInOut(duration: 0.07) }
        .sensoryFeedback(.impact(weight: .light), trigger: nudged)
        .accessibilityElement(children: .contain)
    }

    private var words: String {
        if tab.taken { return "You have this page" }
        let what = tab.claude ?? ""
        return what.isEmpty ? "Claude is here" : "Claude is here · \(what)"
    }
}

/// The pages of the session.
private struct PagesSheet: View {
    let tabs: [PageTab]
    let shown: String?
    let pick: (String) -> Void
    let close: (String) -> Void
    let new: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                ForEach(tabs, id: \.id) { tab in
                    HStack(spacing: 4) {
                        Button {
                            pick(tab.id)
                            dismiss()
                        } label: {
                            HStack(spacing: 14) {
                                Icon(tab.id == shown ? .check : .globe, size: 20)
                                    .foregroundStyle(tab.id == shown ? Color.text1 : .text3)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(tab.title.isEmpty ? Address.short(tab.url) : tab.title)
                                        .type(17, .medium).foregroundStyle(Color.text1)
                                    Text(Address.short(tab.url)).type(14.5).foregroundStyle(Color.text3)
                                }
                                .lineLimit(1)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .frame(minHeight: 64)
                            .contentShape(.rect)
                        }
                        .buttonStyle(SurfaceButton())
                        .accessibilityAddTraits(tab.id == shown ? .isSelected : [])
                        // Claude's own stays with it until it is taken over.
                        if tab.claude == nil || tab.taken {
                            Button { close(tab.id) } label: {
                                Icon(.close, size: 18).foregroundStyle(Color.text3).frame(width: 44, height: 44).contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Close \(tab.title)")
                        }
                    }
                }
                Button {
                    dismiss()
                    new()
                } label: {
                    Label("New page", icon: .plus, size: 20)
                }
                .buttonStyle(PillButton(main: true))
                .padding(.top, 16)
            }
            .padding(.horizontal, 20)
            .padding(.top, 30)
            .padding(.bottom, 20)
            .animation(.glide, value: tabs.map(\.id))
        }
        .scrollBounceBehavior(.basedOnSize)
        .presentationDetents([.medium, .large])
        .presentationBackground(Color.sheet)
        .presentationDragIndicator(.visible)
        .onChange(of: tabs.isEmpty) { _, none in if none { dismiss() } }
    }
}
