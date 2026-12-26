import FeresaLink
import SwiftUI

/// A device's folders, to pick where files to it go.
struct FolderSheet: View {
    let device: PairedDevice
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// The folder that is asked for; `nil` is Downloads.
    @State private var path: String?
    @State private var here: PcFolders?
    @State private var trouble: String?
    @State private var tries = 0
    @State private var opening = false

    init(device: PairedDevice) {
        self.device = device
        _path = State(initialValue: Model.shared.files.folder(on: device.id))
    }

    private struct Asked: Equatable {
        let path: String?
        let tries: Int
        let current: Bool
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(model.hasSeveral ? "Where files go on \(device.name)" : "Where files go").type(20, .semibold).tracking(-0.3)
                .lineLimit(2)
                .accessibilityAddTraits(.isHeader)
                .padding(.init(top: 26, leading: 20, bottom: 10, trailing: 20))
            if let here {
                places(here)
                HStack(spacing: 8) {
                    Text(here.path).type(14).foregroundStyle(Color.text3).lineLimit(1).truncationMode(.head)
                    if opening { ProgressView().controlSize(.mini) }
                }
                    .padding(.init(top: 8, leading: 20, bottom: 4, trailing: 20))
            }
            ScrollView {
                if let trouble {
                    VStack(spacing: 6) {
                        words(trouble)
                        Button("Try again") { tries += 1 }.buttonStyle(QuietButton(color: .text1))
                        if path != nil { Button("Go to Downloads") { go(nil) }.buttonStyle(QuietButton()) }
                    }
                } else if let here {
                    list(here)
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.top, 60)
                }
            }
            .id(here?.path)
            .transition(.opacity)
            Button("Use this folder") {
                guard let here else { return }
                let downloads = here.places.first { $0.name == "Downloads" }?.path
                model.files.use(here.path == downloads ? nil : here.path, on: device.id)
                dismiss()
            }
            .buttonStyle(PillButton(main: true))
            .disabled(here == nil || trouble != nil || opening)
            .padding(.init(top: 8, leading: 16, bottom: 12, trailing: 16))
        }
        .foregroundStyle(Color.text1)
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color.surface)
        .task(id: Asked(path: path, tries: tries, current: model.device(device.id)?.current == true)) {
            do {
                let found = try await model.files.folders(path, on: device.id)
                if Task.isCancelled { return }
                withAnimation(.glide) { (here, trouble, opening) = (found, nil, false) }
            } catch {
                if !Task.isCancelled { withAnimation(.glide) { (trouble, opening) = (error.localizedDescription, false) } }
            }
        }
    }

    private func go(_ to: String?) {
        guard to != path else { return }
        (path, opening) = (to, true)
    }

    private func places(_ here: PcFolders) -> some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(here.places, id: \.path) { chip($0.name, $0.path, here) }
                ForEach(here.drives, id: \.self) { chip(PcPath.name($0), $0, here) }
            }
            .padding(.horizontal, 20)
        }
        .scrollIndicators(.hidden)
    }

    private func chip(_ name: String, _ to: String, _ here: PcFolders) -> some View {
        Button(name) { go(to) }
            .buttonStyle(ChipButton(on: here.path == to))
            .accessibilityAddTraits(here.path == to ? .isSelected : [])
    }

    private func list(_ here: PcFolders) -> some View {
        LazyVStack(spacing: 0) {
            if let up = PcPath.up(here.path) {
                Button { go(up) } label: { row("Up to \(PcPath.name(up))", "arrow.turn.left.up", quiet: true) }
                    .buttonStyle(SurfaceButton())
            }
            ForEach(here.folders, id: \.self) { folder in
                Button { go(PcPath.join(here.path, folder)) } label: { row(folder, "folder") }
                    .buttonStyle(SurfaceButton())
            }
            if here.folders.isEmpty { words("No folders in here.") }
        }
        .padding(.vertical, 4)
    }

    private func row(_ name: String, _ icon: String, quiet: Bool = false) -> some View {
        HStack(spacing: 13) {
            Image(systemName: icon).type(17).foregroundStyle(Color.text2).frame(width: 26)
                .accessibilityHidden(true)
            Text(name).type(16.5, quiet ? .regular : .medium).foregroundStyle(quiet ? Color.text2 : .text1)
                .lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 0)
            if !quiet {
                Image(systemName: "chevron.right").type(14, .medium).foregroundStyle(Color.text3)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 20)
        .frame(minHeight: 52)
    }

    private func words(_ text: String) -> some View {
        Text(text).type(15.5).foregroundStyle(Color.text2).multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.init(top: 60, leading: 40, bottom: 0, trailing: 40))
    }
}
