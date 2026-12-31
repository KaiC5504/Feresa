import FeresaLink
import PhotosUI
import SwiftUI

/// What goes, to which device and into which of its folders.
struct SendSheet: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var pickingPhotos = false
    @State private var pickingFiles = false
    @State private var pickingFolder: PairedDevice?
    @State private var picked: [PhotosPickerItem] = []
    /// Whose Photos or Files button was pressed, as another device can take its place while a picker is up.
    @State private var to = ""
    /// Folders that a device could not find: deleted, or on a drive that is not there now.
    @State private var gone: Set<Spot> = []
    @State private var height: CGFloat = 300
    private var files: Files { model.files }

    private struct Spot: Hashable {
        let device: String
        let path: String
    }

    private struct Asked: Equatable {
        let device: String
        let current: Bool
        let paths: [String]
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(model.hasSeveral ? "Send to" : "Send to your PC").type(21, .semibold).tracking(-0.3)
                    .accessibilityAddTraits(.isHeader)
                    .padding(.init(top: 28, leading: 20, bottom: 14, trailing: 20))
                if let device = files.target { choices(device) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .foregroundStyle(Color.text1)
        .presentationDetents([.height(height)])
        .presentationBackground(Color.sheet)
        .presentationCornerRadius(36)
        .presentationDragIndicator(.visible)
        .photosPicker(
            isPresented: $pickingPhotos, selection: $picked, maxSelectionCount: Files.mostAtOnce,
            matching: .any(of: [.images, .videos]), preferredItemEncoding: .current)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            files.send(items, to: to)
            dismiss()
        }
        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result, !urls.isEmpty else { return }
            files.send(urls, to: to)
            dismiss()
        }
        .sheet(item: $pickingFolder) { FolderSheet(device: $0) }
        .onChange(of: model.asking != nil) { _, asks in
            // What waits comes up under this sheet, but a pick that is under way is not thrown away for it.
            if asks, !pickingPhotos, !pickingFiles, pickingFolder == nil { dismiss() }
        }
        #if DEBUG
        .onAppear { if DemoScreen.asked == .folders { pickingFolder = files.target } }
        #endif
    }

    @ViewBuilder private func choices(_ device: PairedDevice) -> some View {
        let folder = files.folder(on: device.id), favourites = files.favourites(on: device.id)
        let missing = Set(gone.filter { $0.device == device.id }.map(\.path))
        let isMissing = folder.map(missing.contains) == true
        if model.hasSeveral {
            tiles(device)
            Text(device.stands).type(14).foregroundStyle(Color.text3)
                .padding(.init(top: 8, leading: 20, bottom: 0, trailing: 20))
        }
        FolderChips(folder: folder, favourites: favourites, gone: missing, inset: 16) { path in
            withAnimation(.glide) { files.use(path, on: device.id) }
        } rest: {
            Button { pickingFolder = device } label: {
                HStack(spacing: 6) {
                    Icon(.folder, size: 16)
                    Text("Other…")
                }
            }
            .buttonStyle(ChipButton())
            .accessibilityLabel("Another folder")
        }
        .id(device.id)
        .padding(.top, model.hasSeveral ? 12 : 0)
        .task(id: Asked(device: device.id, current: device.current, paths: favourites + [folder].compactMap(\.self))) {
            guard device.current else { return }
            for path in Set(favourites + [folder].compactMap(\.self)) { await look(path, on: device.id) }
        }
        if isMissing, let folder {
            HStack(spacing: 8) {
                Text("\(PcPath.name(folder)) can't be found on \(model.name(device)).").type(15).foregroundStyle(Color.failed)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("Remove") { withAnimation(.glide) { files.forget(folder, on: device.id) } }
                    .buttonStyle(RowWord())
                    .accessibilityLabel("Remove \(PcPath.name(folder))")
            }
            .padding(.init(top: 4, leading: 20, bottom: 0, trailing: 14))
        }
        HStack(spacing: 10) {
            Button { (to, pickingPhotos) = (device.id, true) } label: { Label("Photos", icon: .image, size: 20) }
                .accessibilityLabel("Send photos")
            Button { (to, pickingFiles) = (device.id, true) } label: { Label("Files", icon: .file, size: 20) }
                .accessibilityLabel("Send files")
        }
        .buttonStyle(WideButton())
        .disabled(isMissing)
        .padding(.init(top: 14, leading: 16, bottom: 12, trailing: 16))
    }

    /// Three fit side by side; with more the next one peeks in.
    private func tiles(_ picked: PairedDevice) -> some View {
        let devices = model.home.devices
        return ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(devices, id: \.id) { device in
                    let on = device.id == picked.id
                    Button { withAnimation(.glide) { files.sendsTo = device.id } } label: {
                        VStack(spacing: 7) {
                            Icon(device.icon, size: 24)
                            Text(device.name).type(14.5, .medium).lineLimit(2).minimumScaleFactor(0.8)
                                .multilineTextAlignment(.center)
                        }
                        .foregroundStyle(on ? Color.text1 : .text2)
                        .padding(.horizontal, 8)
                        .frame(maxWidth: .infinity, minHeight: 78, maxHeight: .infinity)
                        .background(on ? Color.button : .clear, in: .rect(cornerRadius: 18, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: 18, style: .continuous)
                                .strokeBorder(on ? Color.white.opacity(0.38) : .hair2)
                        }
                    }
                    .buttonStyle(SurfaceButton())
                    .containerRelativeFrame(
                        .horizontal, count: devices.count > 3 ? 10 : devices.count, span: devices.count > 3 ? 3 : 1, spacing: 8)
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
            // As tall as the tallest, and no taller.
            .fixedSize(horizontal: false, vertical: true)
        }
        .contentMargins(.horizontal, 16, for: .scrollContent)
        .scrollIndicators(.hidden)
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
    }

    private func look(_ path: String, on device: String) async {
        let spot = Spot(device: device, path: path)
        do {
            _ = try await files.folders(path, on: device)
            gone.remove(spot)
        } catch PhoneError.NotFound {
            withAnimation(.glide) { _ = gone.insert(spot) }
        } catch {}
    }
}
