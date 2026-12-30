import FeresaLink
import SwiftUI

/// The session's terminals: each command a card, or the whole screen while a program fills it.
struct TerminalPlace: View {
    let thread: String
    @Binding var barFolded: Bool
    @Environment(Model.self) private var model
    @Environment(\.bar) private var bar
    @Environment(\.accessibilityReduceMotion) private var still
    @ScaledMetric(relativeTo: .body) private var scale = 1.0
    /// The terminal picked here; until then the one used last.
    @State private var chosen: String?
    /// Never kept anywhere else.
    @State private var password = ""
    @State private var typing = false
    @State private var ctrl = false
    @State private var atEnd = true
    @State private var scrolling = false
    @State private var place = ScrollPosition(edge: .bottom)
    @State private var output: Shown?
    @State private var ending: TerminalTab?
    @State private var starting = false
    @State private var trouble: String?
    @State private var room = CGSize.zero
    @State private var rowHeight: CGFloat = Bar.button
    @State private var line: OneByOne<Typed>?
    /// The terminal whose screen shows. A shell that starts has one for a moment too.
    @State private var onScreen: String?

    private struct Shown: Identifiable { let id: UInt64 }
    private struct Typed {
        let terminal: String
        var data: String
        /// The command it sends, to be put back when that fails.
        var command: String?
    }

    private var view: TerminalsView? { model.terminals.flatMap { $0.threadId == thread ? $0 : nil } }
    private var tabs: [TerminalTab] { view?.tabs ?? [] }
    private var away: Bool { model.isAway(thread) }
    /// Not the one turned away from.
    private var page: TerminalPage? { view?.shown.flatMap { chosen == nil || chosen == $0.terminalId ? $0 : nil } }
    private var screen: TerminalScreen? {
        guard let page, let screen = page.screen, onScreen == page.terminalId || running != nil else { return nil }
        return screen
    }
    private var tab: TerminalTab? { tabs.first { $0.id == chosen ?? page?.terminalId } }
    private var running: Command? { page?.commands.last.flatMap { $0.runs ? $0 : nil } }
    private var canType: Bool { !away && page != nil && tab?.ended != true }

    var body: some View {
        Group {
            if view?.tabs?.isEmpty == true {
                LiveEmpty(icon: .terminal, title: "No terminal yet", words: "One you open here runs on \(model.pc(of: thread)), in this session's folder.") {
                    Button("Open a terminal", action: start).buttonStyle(PillButton(main: true)).disabled(starting || away)
                }
                .overlay(alignment: .top) { note }
                .padding(.bottom, bar.room)
            } else if let screen {
                PlainScreen(screen: screen) { typing = canType }
                    .opacity(away ? 0.5 : 1)
                    .overlay(alignment: .bottom) { note.padding(.bottom, 8) }
                    .padding(.bottom, below)
                    .background(alignment: .topLeading) { screenTyping }
            } else {
                cards
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) { if !tabs.isEmpty { switcher } }
        .overlay(alignment: .bottom) {
            if page != nil { bottom.overBar(fades: screen == nil) }
        }
        .background(Color.page.ignoresSafeArea())
        .onGeometryChange(for: CGSize.self) { $0.size } action: { room = $0 }
        // They would stand over the cover, and over what waits.
        .onChange(of: model.lock.covers || model.asking != nil) { _, covered in if covered { (output, ending) = (nil, nil) } }
        // From here on another one used on the PC does not take its place.
        .onChange(of: page?.terminalId, initial: true) { _, id in if chosen == nil, let id { chosen = id } }
        .onChange(of: secret) {
            // What was typed before is a part of it, or one that is no longer asked for.
            password = ""
            if secret, let terminal = page?.terminalId { model.commands[terminal] = nil }
        }
        .sheet(item: $output) { shown in
            if let command = page?.commands.first(where: { $0.number == shown.id }) { CommandOutput(command: command) }
        }
        .confirmationDialog(
            "End \(ending?.title ?? "the terminal")?", isPresented: .init { ending != nil } set: { if !$0 { ending = nil } },
            titleVisibility: .visible, presenting: ending
        ) { tab in
            Button("End it", role: .destructive) { end(tab) }
        } message: { _ in
            Text(page?.terminalId == ending?.id ? running.map { "\($0.text) stops with it." } ?? "What runs in it stops too." : "What runs in it stops too.")
        }
        .task(id: chosen) { model.turn(to: .terminal(threadId: thread, terminalId: chosen)) }
        .onAppear(perform: open)
        .onDisappear { model.turnAway(from: thread, terminals: true) }
        .onChange(of: page?.commands.filter(\.runs).compactMap(\.page) ?? [], initial: true) { _, served in
            if page != nil { LiveLook.served[thread] = served }
        }
        .task(id: page?.screen == nil ? nil : page?.terminalId) {
            onScreen = nil
            guard let page, page.screen != nil else { return }
            do { try await Task.sleep(for: .milliseconds(400)) } catch { return }
            onScreen = page.terminalId
        }
        .task(id: screen == nil) {
            guard screen != nil else { return }
            // The screen takes all the room there is, once the session has set its bar for this place.
            await Task.yield()
            withAnimation(still ? nil : .glide) { barFolded = true }
        }
        .onChange(of: screen == nil) { _, plain in if plain { typing = false } }
        .onChange(of: tabs.map(\.id)) { _, ids in if let chosen, !ids.contains(chosen), !starting { self.chosen = nil } }
    }

    // MARK: The commands

    private var cards: some View {
        ScrollView {
            // Not a lazy stack: that one guesses the heights above and can stand where nothing is drawn. Each card
            // shows a few lines at most.
            VStack(spacing: 12) {
                ForEach(page?.commands ?? [], id: \.number) { command in
                    CommandCard(
                        command: command, cols: cols(in: room.width - 64), live: canType,
                        showAll: { output = Shown(id: $0) }, open: { model.browse($0, in: thread) },
                        stop: { send(Keys.interrupt) }
                    )
                    .equatable()
                }
                if let page, page.commands.isEmpty, page.screen == nil { quiet(page) }
                if tab?.ended == true { Text("This terminal has ended.").type(15).foregroundStyle(Color.text3).padding(.top, 6) }
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)
            .padding(.bottom, 8)
            .opacity(away ? 0.5 : 1)
        }
        .scrollPosition($place)
        .defaultScrollAnchor(.top, for: .alignment)
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .defaultScrollAnchor(atEnd ? .bottom : .top, for: .sizeChanges)
        .onScrollGeometryChange(for: ScrollSeen.self) { ScrollSeen($0) } action: { _, now in
            if scrolling {
                atEnd = now.below < 40
            } else if atEnd, now.below > 1 {
                // The keyboard and the row below take room without a finger having left the end.
                place.scrollTo(y: now.offset + now.below - now.top)
            } else if now.below < 40 {
                atEnd = true
            }
        }
        .onScrollPhaseChange { _, phase in scrolling = phase != .idle }
        .foldsBar($barFolded)
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Color.clear.frame(height: rowHeight + 16 + (bar.covered ? 0 : Bar.height + Bar.gap + bar.edge))
        }
        .overlay {
            if page == nil { Waiting(words: view?.trouble?.localizedDescription ?? (away ? unreachable : nil)) }
        }
        .overlay(alignment: .top) { if page != nil { note } }
    }

    private func quiet(_ page: TerminalPage) -> some View {
        VStack(spacing: 6) {
            Text("Ready").type(18, .semibold).foregroundStyle(Color.text1)
            if let folder = page.folder {
                Text(folder).type(14, .regular, .monospaced).foregroundStyle(Color.text3).multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 80)
    }

    private var unreachable: String { "Can't reach \(model.pc(of: thread)). This is how it was." }

    @ViewBuilder private var note: some View {
        if let words = trouble ?? (away ? unreachable : view?.trouble?.localizedDescription) {
            LiveNote(words: words).padding(.top, 8).transition(.opacity)
        }
    }

    // MARK: Which terminal

    private var switcher: some View {
        HStack(spacing: 6) {
            ScrollView(.horizontal) {
                HStack(spacing: 8) {
                    ForEach(tabs, id: \.id) { tab in
                        if tab.id == self.tab?.id { current(tab) } else {
                            Button { chosen = tab.id } label: { name(tab) }.buttonStyle(ChipButton())
                        }
                    }
                }
                .padding(.leading, 16)
            }
            .scrollIndicators(.hidden)
            .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            Button(action: start) { Icon(.plus, size: 20).foregroundStyle(Color.text1).frame(width: 44, height: 44).contentShape(.rect) }
                .buttonStyle(.plain)
                .disabled(starting || away)
                .opacity(starting || away ? 0.4 : 1)
                .accessibilityLabel("New terminal")
                .padding(.trailing, 10)
        }
        .padding(.top, 4)
        .padding(.bottom, 4)
        .background {
            LinearGradient(
                stops: [.init(color: .page, location: 0.75), .init(color: .page.opacity(0), location: 1)],
                startPoint: .top, endPoint: .bottom
            )
            .ignoresSafeArea(edges: .top)
        }
    }

    private func current(_ tab: TerminalTab) -> some View {
        Menu {
            if let folder = page?.folder { Button("Copy folder", menu: .copy) { UIPasteboard.general.string = folder } }
            Button(role: .destructive) { askToEnd(tab) } label: {
                Label { Text(tab.ended ? "Close" : "End") } icon: { Image(menu: .close) }
            }
            .disabled(away)
        } label: {
            Chip(on: true) {
                HStack(spacing: 8) {
                    name(tab)
                    Icon(.more, size: 16)
                }
            }
        }
        .accessibilityLabel(tab.host.map { "\(tab.title) on \($0)" } ?? tab.title)
        .accessibilityAddTraits(.isSelected)
        .accessibilityHint("Shows what can be done with it")
    }

    private func name(_ tab: TerminalTab) -> some View {
        HStack(spacing: 6) {
            Text(tab.title)
            if let host = tab.host { Text(host).opacity(0.65) }
        }
    }

    private func askToEnd(_ tab: TerminalTab) {
        // Of one that has not come yet nobody knows.
        if !tab.ended, page?.terminalId != tab.id || running != nil || page?.screen != nil { ending = tab } else { end(tab) }
    }

    private func end(_ tab: TerminalTab) {
        ending = nil
        Task {
            trouble = await model.endTerminal(tab.id, of: thread)
            if trouble == nil, chosen == tab.id { chosen = nil }
        }
    }

    private func start() {
        guard !starting else { return }
        starting = true
        Task {
            do {
                chosen = try await model.startTerminal(
                    in: thread, cols: min(max(cols(in: room.width - 64), 60), 400), rows: min(max(Int(room.height / (22 * scale)), 12), 200))
                trouble = nil
            } catch {
                trouble = error.localizedDescription
            }
            starting = false
        }
    }

    // MARK: Typing

    /// What stands under the screen, down to the safe area.
    private var below: CGFloat { rowHeight + 12 + (bar.covered ? 8 : bar.isButton ? bar.edge : Bar.height + Bar.gap + bar.edge) }

    private var bottom: some View {
        VStack(spacing: 8) {
            if screen != nil {
                TerminalKeys(ctrl: $ctrl, press: send).padding(.horizontal, -12)
                HStack(alignment: .bottom, spacing: 10) {
                    PlaceButton()
                    Button { typing.toggle() } label: {
                        HStack {
                            Text(typing ? "Typing into the program" : "Tap to type").type(16).foregroundStyle(Color.text2)
                            Spacer()
                            Icon(typing ? .chevronDown : .edit, size: 20).foregroundStyle(Color.text1)
                        }
                        .padding(.horizontal, 20)
                        .frame(height: Bar.button)
                        .glassEffect(.regular.interactive(), in: .capsule)
                        .contentShape(.capsule)
                    }
                    .buttonStyle(.plain)
                    .contextMenu { Button("Paste") { if let text = UIPasteboard.general.string { send(text) } } }
                }
            } else {
                if !again.isEmpty, running == nil || typing == false { chips }
                HStack(alignment: .bottom, spacing: 10) {
                    PlaceButton()
                    field
                }
            }
        }
        .disabled(!canType)
        .opacity(canType ? 1 : 0.5)
        .keepsKeyboard()
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { rowHeight = $0 }
    }

    private var again: [String] { running == nil ? Output.again(page?.commands.map(\.text) ?? []) : [] }

    private var chips: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(again, id: \.self) { command in
                    Button {
                        text.wrappedValue = command
                        typing = true
                    } label: {
                        Text(command)
                            .type(14, .regular, .monospaced)
                            .foregroundStyle(Color.text1)
                            .lineLimit(1)
                            .frame(maxWidth: 240)
                            .fixedSize()
                            .padding(.horizontal, 14)
                            .frame(height: 38)
                            .glassEffect(.regular.interactive(), in: .capsule)
                            .padding(.vertical, 3)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Puts it in the field")
                }
            }
            .padding(.horizontal, 16)
        }
        .scrollIndicators(.hidden)
        .scrollClipDisabled()
        .padding(.horizontal, -16)
    }

    private var secret: Bool {
        running?.lines.last.map { Output.asksForSecret([$0].plain) } ?? false
    }

    private var text: Binding<String> {
        if secret { return $password }
        let terminal = page?.terminalId ?? ""
        return Binding { model.commands[terminal] ?? "" } set: { model.commands[terminal] = $0.isEmpty ? nil : $0 }
    }

    private var field: some View {
        // An empty answer is one too: many programs wait for Return alone.
        let ready = !text.wrappedValue.isEmpty || running != nil
        return HStack(spacing: 8) {
            CodeField(
                text: text, active: $typing, prompt: secret ? "Type the password" : running == nil ? "Type a command" : "Answer it",
                kind: .init(secret: secret, enter: .send), enter: enter
            )
            .frame(height: Bar.button)
            Button(action: enter) {
                Icon(.up, size: 20)
                    .foregroundStyle(ready ? Color.page : .text3)
                    .frame(width: 40, height: 40)
                    .background(ready ? Color.text1 : .button, in: .circle)
                    .padding(2)
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .disabled(!ready)
            .accessibilityLabel("Send")
        }
        .padding(.leading, 20)
        .padding(.trailing, 6)
        .glassEffect(.regular.interactive(), in: .capsule)
        .contentShape(.capsule)
        .onTapGesture { typing = true }
    }

    private var screenTyping: some View {
        DirectTyping(
            kind: .init(), active: $typing,
            typed: { typed in
                send(ctrl ? Keys.withCtrl(typed) : typed)
                ctrl = false
            },
            delete: { send(Keys.backspace) }, enter: { send(Keys.enter) }
        )
        .frame(width: 1, height: 1)
    }

    private func enter() {
        let command = text.wrappedValue
        guard canType, !command.isEmpty || running != nil else { return }
        send(command + Keys.enter, command: secret ? nil : command)
        text.wrappedValue = ""
        place.scrollTo(edge: .bottom)
        atEnd = true
    }

    private func send(_ data: String) { send(data, command: nil) }

    private func send(_ data: String, command: String?) {
        guard let terminal = page?.terminalId else { return }
        for part in Keys.parts(data) { line?.add(Typed(terminal: terminal, data: part, command: command)) }
    }

    private func open() {
        guard line == nil else { return }
        line = OneByOne { one, next in
            one.terminal == next.terminal && one.data.utf8.count + next.data.utf8.count <= 60_000 ? Typed(terminal: one.terminal, data: one.data + next.data, command: one.command ?? next.command) : nil
        } send: { [model, thread] typed in
            let said = await model.pass(typed.data, to: typed.terminal, of: thread)
            if said != trouble { withAnimation(.glide) { trouble = said } }
            if said != nil, let command = typed.command, model.commands[typed.terminal] == nil {
                model.commands[typed.terminal] = command
            }
            return said == nil
        }
    }

    private func cols(in width: CGFloat) -> Int {
        let letter = UIFont.monospacedSystemFont(ofSize: 14 * scale, weight: .regular)
        let wide = ("0" as NSString).size(withAttributes: [.font: letter]).width
        return max(20, Int(width / max(wide, 1)))
    }
}

/// Nothing has come yet. A short wait shows nothing at all.
struct Waiting: View {
    let words: String?
    @State private var long = false

    var body: some View {
        ZStack {
            // Takes its room and starts its wait before there is anything to show.
            Color.clear
            if let words {
                Text(words).type(16).foregroundStyle(Color.text2).multilineTextAlignment(.center).padding(.horizontal, 36)
            } else if long {
                ProgressView().tint(Color.text2)
            }
        }
        .task {
            try? await Task.sleep(for: .milliseconds(500))
            long = true
        }
    }
}
