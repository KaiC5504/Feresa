import FeresaLink
import QuickLook
import SwiftUI

/// All that went and came: what is on its way or failed on top, and what is over by day.
struct FilesPage: View {
    /// What the Send button takes above the bar.
    static let sendRoom: CGFloat = 52 + Bar.gap

    @Environment(Model.self) private var model
    @State private var query = ""
    @State private var showsOlder = false
    @State private var asksToClear = false
    @State private var shown: URL?
    /// Everything of the transfer that is open, to swipe through.
    @State private var beside: [URL] = []
    private var files: Files { model.files }

    var body: some View {
        @Bindable var files = model.files
        VStack(spacing: 0) {
            PlaceTitle(text: "Files")
            list.placeList(.files)
        }
        .sheet(isPresented: $files.isSending) { SendSheet() }
        .quickLookPreview($shown, in: beside)
        .onChange(of: model.lock.covers) { _, covers in
            if covers {
                // They would stand over the cover.
                (files.isSending, asksToClear, shown) = (false, false, nil)
            } else {
                files.looked()
            }
        }
        .onChange(of: model.isAt(.files), initial: true) { _, now in
            // A chat that a notification opens would stay under the sheet.
            if now { files.looked() } else { files.isSending = false }
        }
    }

    private var list: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if !files.transfers.isEmpty { search }
                if !files.notices.isEmpty { notices.transition(.scale(scale: 0.9).combined(with: .opacity)) }
                if files.transfers.isEmpty, files.gathering.isEmpty {
                    nothing
                } else {
                    let found = files.transfers.filter(matches)
                    let open = found.filter { $0.state != .done }
                    if !open.isEmpty || !files.gathering.isEmpty { onTheWay(open) }
                    // By the clock, as the page can stand open over midnight.
                    TimelineView(.everyMinute) { now in finished(found.filter { $0.state == .done }, now.date) }
                    if found.isEmpty, !words.isEmpty {
                        Text("Nothing with \u{201C}\(words)\u{201D}.").foregroundStyle(Color.text2)
                            .frame(maxWidth: .infinity)
                            .padding(.init(top: 40, leading: 40, bottom: 0, trailing: 40))
                    }
                }
            }
            .padding(.top, 6)
            .padding(.bottom, Self.sendRoom)
        }
        .scrollDismissesKeyboard(.interactively)
    }

    // MARK: Finding one

    private var words: String { query.trimmingCharacters(in: .whitespaces) }

    private func matches(_ transfer: Transfer) -> Bool {
        if words.isEmpty { return true }
        let place = transfer.incoming ? nil : PcPath.name(transfer.folder)
        return ([place, model.device(transfer.device)?.name].compactMap(\.self) + transfer.names + transfer.files)
            .contains { $0.localizedStandardContains(words) }
    }

    private var search: some View {
        HStack(spacing: 9) {
            Icon(.find, size: 19).foregroundStyle(Color.text3)
            TextField("Find a file", text: $query, prompt: Text("Find a file").foregroundStyle(Color.text3))
                .type(17)
                .submitLabel(.search)
                .autocorrectionDisabled()
            if !query.isEmpty {
                Button { query = "" } label: {
                    Icon(.close, size: 17).foregroundStyle(Color.text2).frame(width: 44, height: 44).contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear the search")
                .padding(.trailing, -10)
            }
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 46)
        .background(Color.composer, in: .capsule)
        .overlay(Capsule().strokeBorder(Color.hair2))
        .keepsKeyboard()
        .padding(.init(top: 0, leading: 16, bottom: 4, trailing: 16))
    }

    // MARK: What is there

    private func onTheWay(_ open: [Transfer]) -> some View {
        VStack(spacing: 0) {
            ForEach(files.gathering) { one in
                if one.id != files.gathering.first?.id { RowLine() }
                GatheringRow(gathering: one)
            }
            ForEach(open, id: \.id) { transfer in
                if transfer.id != open.first?.id || !files.gathering.isEmpty { RowLine() }
                OpenRow(transfer: transfer)
            }
        }
        .surface()
        .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
        .transition(.scale(scale: 0.9).combined(with: .opacity))
    }

    @ViewBuilder private func finished(_ done: [Transfer], _ now: Date) -> some View {
        let days = Day.of(done), calendar = Calendar.current
        let yesterday = calendar.date(byAdding: .day, value: -1, to: calendar.startOfDay(for: now)) ?? now
        let old = days.filter { $0.id < yesterday }
        let showsAll = showsOlder || !words.isEmpty
        VStack(alignment: .leading, spacing: 0) {
            ForEach(showsAll ? days : days.filter { $0.id >= yesterday }) { day in
                SectionTitle(text: day.name(now)).padding(.init(top: 22, leading: 20, bottom: 8, trailing: 20))
                VStack(spacing: 0) {
                    ForEach(day.transfers, id: \.id) { transfer in
                        if transfer.id != day.transfers.first?.id { RowLine() }
                        DoneRow(transfer: transfer) { open(transfer) }
                    }
                }
                .surface()
                .padding(.horizontal, 16)
            }
            if !showsAll, !old.isEmpty {
                Button { withAnimation(.glide) { showsOlder = true } } label: {
                    HStack {
                        Text("\(old.map(\.transfers.count).reduce(0, +)) older").type(16).foregroundStyle(Color.text2)
                        Spacer()
                        Icon(.chevronDown, size: 19).foregroundStyle(Color.text3)
                    }
                    .padding(.horizontal, 16)
                    .frame(minHeight: 52)
                    .surface()
                }
                .buttonStyle(SurfaceButton())
                .padding(.init(top: 14, leading: 16, bottom: 0, trailing: 16))
            }
            if !done.isEmpty, words.isEmpty {
                Button("Clear finished") { asksToClear = true }.buttonStyle(QuietButton())
                    .padding(.top, 8)
                    .confirmationDialog("Clear all that is finished?", isPresented: $asksToClear, titleVisibility: .visible) {
                        Button("Clear") {
                            files.clearDone()
                            showsOlder = false
                        }
                    } message: {
                        Text("It only leaves this list. The files stay where they are.")
                    }
            }
        }
    }

    private func open(_ transfer: Transfer) {
        beside = files.here(transfer)
        shown = beside.first
        if beside.isEmpty { files.gone() }
    }

    private var notices: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(files.notices, id: \.self) { Text($0).type(15.5).foregroundStyle(Color.text2) }
            HStack {
                Spacer()
                Button("OK") { files.dismissNotices() }.buttonStyle(RowWord())
            }
            .padding(.vertical, -10)
        }
        .padding(16)
        .surface()
        .padding(.init(top: 10, leading: 16, bottom: 0, trailing: 16))
    }

    private var nothing: some View {
        VStack(spacing: 14) {
            StatusMark(kind: .finished, size: 56).accessibilityHidden(true)
            Text("Nothing sent yet").type(20, .semibold)
            Text("What you send shows here, and so does what comes to your iPhone.").foregroundStyle(Color.text2)
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.init(top: 130, leading: 40, bottom: 0, trailing: 40))
    }
}

/// What was over on one day, the newest first.
private struct Day: Identifiable {
    /// Its first moment.
    let id: Date
    let transfers: [Transfer]

    static func of(_ done: [Transfer]) -> [Day] {
        Dictionary(grouping: done) { Calendar.current.startOfDay(for: $0.at) }
            .map { Day(id: $0, transfers: $1.sorted { $0.atMs > $1.atMs }) }
            .sorted { $0.id > $1.id }
    }

    func name(_ now: Date) -> String {
        let calendar = Calendar.current
        switch calendar.dateComponents([.day], from: id, to: calendar.startOfDay(for: now)).day ?? 0 {
        case ...0: return "Today"
        case 1: return "Yesterday"
        default:
            let day = Date.FormatStyle.dateTime.weekday(.abbreviated).day().month(.abbreviated)
            return id.formatted(calendar.isDate(id, equalTo: now, toGranularity: .year) ? day : day.year())
        }
    }
}

private extension Transfer {
    var at: Date { Date(timeIntervalSince1970: Double(atMs) / 1000) }
}

/// A short word at the end of a row.
struct RowWord: ButtonStyle {
    var color = Color.text1

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(15.5, .medium)
            .foregroundStyle(color)
            .fixedSize()
            .padding(.horizontal, 6)
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(.rect)
            .opacity(configuration.isPressed ? 0.6 : 1)
    }
}

private struct RowLine: View {
    var body: some View { Rectangle().fill(Color.hair).frame(height: 1) }
}

private struct FileTile: View {
    let icon: IconName
    var color = Color.text2

    var body: some View {
        Icon(icon, size: 22)
            .foregroundStyle(color)
            .frame(width: 42, height: 42)
            .background(Color.raised, in: .rect(cornerRadius: 12, style: .continuous))
    }
}

private struct GatheringRow: View {
    let gathering: Gathering
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 13) {
                FileTile(icon: .upload)
                VStack(alignment: .leading, spacing: 1) {
                    Text(gathering.title).type(16.5, .medium)
                    Text("\(gathering.done) of \(gathering.total). What is in iCloud takes a while.")
                        .type(14).monospacedDigit().foregroundStyle(Color.text3)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .combine)
                Button("Cancel") { model.files.cancel(gathering) }.buttonStyle(RowWord(color: .text2))
            }
            MoveBar(fraction: Double(gathering.done) / Double(max(gathering.total, 1)))
        }
        .padding(.init(top: 12, leading: 16, bottom: 12, trailing: 12))
    }
}

/// One that is waiting, moving or failed.
private struct OpenRow: View {
    let transfer: Transfer
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 13) {
                FileTile(icon: transfer.isOpen ? transfer.incoming ? .download : .upload : .warn, color: transfer.isOpen ? .text2 : .failed)
                VStack(alignment: .leading, spacing: 1) {
                    Text(transfer.title).type(16.5, .medium).lineLimit(1).truncationMode(.middle)
                    Text(line).type(14).monospacedDigit().foregroundStyle(transfer.isOpen ? Color.text3 : .failed)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .combine)
                if transfer.isOpen {
                    Button("Cancel") { model.files.drop(transfer) }.buttonStyle(RowWord(color: .text2))
                } else {
                    Button { model.files.drop(transfer) } label: { Icon(.close, size: 18) }
                        .buttonStyle(RowWord(color: .text2))
                        .accessibilityLabel("Remove from the list")
                }
            }
            if transfer.state == .moving { MoveBar(fraction: Double(transfer.moved) / Double(max(transfer.bytes, 1))) }
            Notes(notes: transfer.notes)
        }
        .padding(.init(top: 12, leading: 16, bottom: 12, trailing: 12))
    }

    private var line: String {
        let device = model.device(transfer.device)
        let pc = model.name(device)
        let place = transfer.incoming ? "From \(pc)" : model.hasSeveral ? "To \(pc)" : "To \(PcPath.name(transfer.folder))"
        return switch transfer.state {
        case .waiting where device?.current != true: transfer.incoming ? "\(place), waiting for it" : "Waiting for \(pc)"
        case .waiting: "\(place), waiting its turn"
        case .moving, .done: "\(place), \(FileSize.part(transfer.moved, of: transfer.bytes))"
        case .failed(let why): why
        }
    }
}

private struct DoneRow: View {
    let transfer: Transfer
    let open: () -> Void
    @Environment(Model.self) private var model

    var body: some View {
        Group {
            if transfer.incoming {
                Button(action: open) { row }.buttonStyle(SurfaceButton()).accessibilityHint("Opens it")
            } else {
                row
            }
        }
        .contentShape(.contextMenuPreview, .rect(cornerRadius: 16, style: .continuous))
        .contextMenu { Button("Remove from the list", menu: .close) { model.files.drop(transfer) } }
    }

    private var row: some View {
        HStack(spacing: 13) {
            Icon(transfer.incoming ? .download : .upload, size: 20).foregroundStyle(Color.text3)
            VStack(alignment: .leading, spacing: 1) {
                Text(transfer.title).type(16).lineLimit(1).truncationMode(.middle)
                Text(line).type(14).monospacedDigit().foregroundStyle(Color.text3).lineLimit(1).truncationMode(.middle)
                Notes(notes: transfer.notes).padding(.top, transfer.notes.isEmpty ? 0 : 4)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if transfer.incoming { Icon(.chevron, size: 17).foregroundStyle(Color.text3) }
        }
        .padding(.init(top: 9, leading: 16, bottom: 9, trailing: 14))
        .frame(minHeight: 56)
        .contentShape(.rect)
    }

    private var line: String {
        let pc = model.name(model.device(transfer.device))
        let place = transfer.incoming ? "From \(pc)" : "In \(PcPath.name(transfer.folder)) on \(pc)"
        return "\(place), \(transfer.at.formatted(date: .omitted, time: .shortened))"
    }
}

private struct Notes: View {
    let notes: [String]

    var body: some View {
        if !notes.isEmpty {
            VStack(alignment: .leading, spacing: 4) { ForEach(notes, id: \.self) { Text($0) } }
                .type(14)
                .foregroundStyle(Color.text2)
        }
    }
}
