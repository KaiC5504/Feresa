import FeresaLink
import PhotosUI
import QuickLook
import SwiftUI

/// Sends photos and files to the PC, and shows all that went and came.
struct FilesPage: View {
    @Environment(Model.self) private var model
    @State private var pickingPhotos = false
    @State private var pickingFiles = false
    @State private var pickingFolder = false
    @State private var picked: [PhotosPickerItem] = []
    @State private var shown: URL?
    /// Everything of the transfer that is open, to swipe through.
    @State private var beside: [URL] = []
    private var files: Files { model.files }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if model.away {
                    AwayCard(then: "What you send now goes when it is back.")
                        .padding(.bottom, 10)
                        .transition(.scale(scale: 0.86).combined(with: .opacity))
                }
                HStack(spacing: 10) {
                    tile("Send photos", "photo.on.rectangle") { pickingPhotos = true }
                    tile("Send files", "doc") { pickingFiles = true }
                }
                .padding(.horizontal, 16)
                goesTo
                if !files.notices.isEmpty { notices.transition(.scale(scale: 0.9).combined(with: .opacity)) }
                if files.transfers.isEmpty, files.gathering.isEmpty {
                    nothing
                } else {
                    SectionTitle(text: "Sent and received")
                        .padding(.init(top: 24, leading: 20, bottom: 2, trailing: 20))
                    ForEach(files.gathering) { one in
                        GatheringCard(gathering: one).transition(.scale(scale: 0.9).combined(with: .opacity))
                    }
                    ForEach(files.transfers, id: \.id) { transfer in
                        TransferCard(transfer: transfer) { open(transfer) }
                            .transition(.scale(scale: 0.9).combined(with: .opacity))
                    }
                }
            }
            .padding(.top, 6)
            .padding(.bottom, 40)
            .animation(.glide, value: model.away)
        }
        .scrollIndicators(.hidden)
        .background(Color.page)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Text("Files").type(22, .semibold).tracking(-0.4).fixedSize()
                    .accessibilityAddTraits(.isHeader)
            }
            .sharedBackgroundVisibility(.hidden)
        }
        .photosPicker(
            isPresented: $pickingPhotos, selection: $picked, maxSelectionCount: Files.mostAtOnce,
            matching: .any(of: [.images, .videos]), preferredItemEncoding: .current)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            files.send(items)
        }
        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { files.send(urls) }
        }
        .sheet(isPresented: $pickingFolder) { FolderSheet() }
        .quickLookPreview($shown, in: beside)
        .onChange(of: model.lock.covers) { _, covers in
            if covers {
                // They would stand over the cover.
                (pickingPhotos, pickingFiles, pickingFolder, shown) = (false, false, false, nil)
            } else {
                files.looked()
            }
        }
        .onAppear {
            files.looked()
            #if DEBUG
            if DemoScreen.asked == .folders { pickingFolder = true }
            #endif
        }
    }

    private func open(_ transfer: Transfer) {
        beside = files.here(transfer)
        shown = beside.first
        if beside.isEmpty { files.gone() }
    }

    private func tile(_ title: String, _ icon: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 18) {
                Image(systemName: icon).type(21).frame(minHeight: 26)
                Text(title).type(17, .semibold)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 15)
            .frame(maxWidth: .infinity, minHeight: 104, alignment: .leading)
            .surface()
        }
        .buttonStyle(SurfaceButton())
    }

    private var goesTo: some View {
        Button { pickingFolder = true } label: {
            HStack(spacing: 12) {
                Image(systemName: "folder").type(17).foregroundStyle(Color.text2)
                Text("Goes to").type(16.5).fixedSize()
                Spacer(minLength: 8)
                Text(PcPath.name(files.folder)).type(15.5).foregroundStyle(Color.text3).lineLimit(1)
                    .truncationMode(.middle)
                Image(systemName: "chevron.right").type(14, .medium).foregroundStyle(Color.text3)
            }
            .padding(.horizontal, 16)
            .frame(minHeight: 56)
            .surface()
        }
        .buttonStyle(SurfaceButton())
        .accessibilityHint("Picks another folder on your PC")
        .padding(.init(top: 10, leading: 16, bottom: 0, trailing: 16))
    }

    private var notices: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(files.notices, id: \.self) { Text($0).type(15.5).foregroundStyle(Color.text2) }
            HStack {
                Spacer()
                Button("OK") { files.dismissNotices() }.buttonStyle(WordButton())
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
            Text("What you send to your PC shows here, and so does what it sends you.").foregroundStyle(Color.text2)
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.init(top: 90, leading: 40, bottom: 0, trailing: 40))
    }
}

/// A short word at the end of a card.
private struct WordButton: ButtonStyle {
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

private struct FileTile: View {
    let icon: String

    var body: some View {
        Image(systemName: icon)
            .type(17, .medium)
            .foregroundStyle(Color.text2)
            .frame(width: 42, height: 42)
            .background(Color.raised, in: .rect(cornerRadius: 12, style: .continuous))
            .accessibilityHidden(true)
    }
}

private struct GatheringCard: View {
    let gathering: Gathering
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 13) {
                FileTile(icon: "tray.and.arrow.up")
                VStack(alignment: .leading, spacing: 1) {
                    Text(gathering.title).type(16.5, .medium)
                    Text("\(gathering.done) of \(gathering.total). What is in iCloud takes a while.")
                        .type(14).monospacedDigit().foregroundStyle(Color.text3)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .combine)
                Button("Cancel") { model.files.cancel(gathering) }.buttonStyle(WordButton(color: .text2))
            }
            MoveBar(fraction: Double(gathering.done) / Double(max(gathering.total, 1)))
        }
        .padding(.init(top: 14, leading: 16, bottom: 14, trailing: 14))
        .surface()
        .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
    }
}

private struct TransferCard: View {
    let transfer: Transfer
    let open: () -> Void
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 13) {
                FileTile(icon: transfer.incoming ? "arrow.down" : "arrow.up")
                VStack(alignment: .leading, spacing: 1) {
                    Text(transfer.title).type(16.5, .medium).lineLimit(1).truncationMode(.middle)
                    TimelineView(.everyMinute) { now in
                        Text(line(now.date)).type(14).monospacedDigit().foregroundStyle(hasFailed ? Color.failed : .text3)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .combine)
                if transfer.isOpen {
                    Button("Cancel") { model.files.drop(transfer) }.buttonStyle(WordButton(color: .text2))
                } else if transfer.incoming, transfer.state == .done {
                    Button("Open", action: open).buttonStyle(WordButton())
                }
            }
            if transfer.state == .moving { MoveBar(fraction: Double(transfer.moved) / Double(max(transfer.bytes, 1))) }
            if !transfer.notes.isEmpty {
                VStack(alignment: .leading, spacing: 4) { ForEach(transfer.notes, id: \.self) { Text($0) } }
                    .type(14)
                    .foregroundStyle(Color.text2)
            }
        }
        .padding(.init(top: 14, leading: 16, bottom: 14, trailing: 14))
        .surface()
        .contentShape(.contextMenuPreview, .rect(cornerRadius: 20, style: .continuous))
        .contextMenu {
            if !transfer.isOpen {
                Button("Remove from the list", systemImage: "xmark") { model.files.drop(transfer) }
            }
        }
        .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
    }

    private var hasFailed: Bool { if case .failed = transfer.state { true } else { false } }

    private func line(_ now: Date) -> String {
        let place = transfer.incoming ? "From your PC" : "To \(PcPath.name(transfer.folder))"
        return switch transfer.state {
        case .waiting where !model.home.current: transfer.incoming ? "\(place), waiting for it" : "Waiting for your PC"
        case .waiting: "\(place), waiting its turn"
        case .moving: "\(place), \(FileSize.part(transfer.moved, of: transfer.bytes))"
        case .done where transfer.incoming: "\(place), \(Ago.phrase(since: transfer.atMs, now: now))"
        case .done: "In \(PcPath.name(transfer.folder)) on your PC"
        case .failed(let why): why
        }
    }
}
