import FeresaLink
import PhotosUI
import QuickLook
import SwiftUI

/// Sends photos and files to any device, and shows all that went and came.
struct FilesPage: View {
    @Environment(Model.self) private var model
    @State private var pickingPhotos = false
    @State private var pickingFiles = false
    @State private var pickingFolder: PairedDevice?
    /// Whose Photos or Files button was pressed.
    @State private var to = ""
    @State private var picked: [PhotosPickerItem] = []
    @State private var shown: URL?
    /// Everything of the transfer that is open, to swipe through.
    @State private var beside: [URL] = []
    private var files: Files { model.files }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(model.home.devices, id: \.id) { device in
                    DeviceRow(
                        device: device, open: device.id == unfolded,
                        toggle: { withAnimation(.glide) { files.unfolded = device.id == unfolded ? "" : device.id } },
                        photos: { (to, pickingPhotos) = (device.id, true) },
                        files: { (to, pickingFiles) = (device.id, true) }, folder: { pickingFolder = device })
                }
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
            files.send(items, to: to)
        }
        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { files.send(urls, to: to) }
        }
        .sheet(item: $pickingFolder) { FolderSheet(device: $0) }
        .quickLookPreview($shown, in: beside)
        .onChange(of: model.lock.covers) { _, covers in
            if covers {
                // They would stand over the cover.
                (pickingPhotos, pickingFiles, pickingFolder, shown) = (false, false, nil, nil)
            } else {
                files.looked()
            }
        }
        .onAppear {
            files.looked()
            #if DEBUG
            if DemoScreen.asked == .folders { pickingFolder = model.home.devices.first }
            #endif
        }
    }

    private func open(_ transfer: Transfer) {
        beside = files.here(transfer)
        shown = beside.first
        if beside.isEmpty { files.gone() }
    }

    /// Empty once the owner closed them all.
    private var unfolded: String? {
        if files.unfolded == "" { return nil }
        return (model.device(files.unfolded) ?? model.home.devices.first)?.id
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
            Text("What you send shows here, and so does what comes to your iPhone.").foregroundStyle(Color.text2)
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.init(top: 90, leading: 40, bottom: 0, trailing: 40))
    }
}

/// A device, which unfolds to what can be sent to it and where that goes.
private struct DeviceRow: View {
    let device: PairedDevice
    let open: Bool
    let toggle: () -> Void
    let photos: () -> Void
    let files: () -> Void
    let folder: () -> Void
    @Environment(Model.self) private var model

    var body: some View {
        VStack(spacing: 0) {
            Button(action: toggle) {
                HStack(spacing: 14) {
                    Image(systemName: device.icon).type(19).foregroundStyle(Color.text2).frame(width: 28)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(device.name).type(17, .semibold).lineLimit(1)
                        Text(device.stands).type(14).foregroundStyle(Color.text3)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Image(systemName: "chevron.right").type(14, .medium).foregroundStyle(Color.text3)
                        .rotationEffect(.degrees(open ? 90 : 0))
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 16)
                .frame(minHeight: 66)
            }
            .buttonStyle(SurfaceButton())
            .accessibilityValue(open ? "Open" : "Closed")
            if open {
                VStack(spacing: 6) {
                    HStack(spacing: 10) {
                        Button("Photos", action: photos).accessibilityLabel("Send photos")
                        Button("Files", action: files).accessibilityLabel("Send files")
                    }
                    .buttonStyle(PillButton())
                    goesTo
                }
                .padding(.init(top: 2, leading: 16, bottom: 6, trailing: 16))
                .transition(.opacity)
            }
        }
        .surface()
        .clipShape(.rect(cornerRadius: 20, style: .continuous))
        .padding(.init(top: 4, leading: 16, bottom: 6, trailing: 16))
    }

    private var goesTo: some View {
        Button(action: folder) {
            HStack(spacing: 12) {
                Image(systemName: "folder").type(16).foregroundStyle(Color.text2)
                Text("Goes to").type(16).fixedSize()
                Spacer(minLength: 8)
                Text(PcPath.name(model.files.folder(on: device.id))).type(15.5).foregroundStyle(Color.text3).lineLimit(1)
                    .truncationMode(.middle)
                Image(systemName: "chevron.right").type(14, .medium).foregroundStyle(Color.text3)
            }
            .padding(.horizontal, 4)
            .frame(minHeight: 48)
        }
        .buttonStyle(SurfaceButton())
        .accessibilityHint("Picks another folder there")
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
        let device = model.device(transfer.device)
        let pc = model.name(device)
        let place = transfer.incoming ? "From \(pc)" : model.hasSeveral ? "To \(pc)" : "To \(PcPath.name(transfer.folder))"
        return switch transfer.state {
        case .waiting where device?.current != true: transfer.incoming ? "\(place), waiting for it" : "Waiting for \(pc)"
        case .waiting: "\(place), waiting its turn"
        case .moving: "\(place), \(FileSize.part(transfer.moved, of: transfer.bytes))"
        case .done where transfer.incoming: "\(place), \(Ago.phrase(since: transfer.atMs, now: now))"
        case .done: "In \(PcPath.name(transfer.folder)) on \(pc)"
        case .failed(let why): why
        }
    }
}
