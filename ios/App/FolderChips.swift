import SwiftUI

/// The folders of a device that files can go to at a tap: its Downloads, its favourites and the one picked now.
struct FolderChips<Rest: View>: View {
    let folder: String?
    let favourites: [String]
    var gone: Set<String> = []
    let inset: CGFloat
    let pick: (String?) -> Void
    @ViewBuilder let rest: Rest

    private var offered: [String?] { PcPath.offered(folder, favourites) }

    var body: some View {
        ScrollViewReader { reader in
            ScrollView(.horizontal) {
                HStack(spacing: 8) {
                    ForEach(offered, id: \.self) { path in chip(path).id(path) }
                    rest
                }
                .padding(.horizontal, inset)
            }
            .scrollIndicators(.hidden)
            .onAppear { reader.scrollTo(folder, anchor: .center) }
        }
    }

    private func chip(_ path: String?) -> some View {
        let on = path == folder
        let missing = path.map(gone.contains) == true
        return Button { pick(path) } label: {
            HStack(spacing: 6) {
                if let path, favourites.contains(path) { Icon(.starred, size: 14) }
                Text(PcPath.name(path, among: offered))
            }
            .foregroundStyle(missing ? (on ? Color(hex: 0xa3231f) : .failed) : on ? .well : .text2)
        }
        .buttonStyle(ChipButton(on: on))
        .accessibilityValue(missing ? "Can't be found" : "")
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}
