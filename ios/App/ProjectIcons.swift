import FeresaLink
import SwiftUI

/// Fetches the icons of the projects on Home that this iPhone does not have yet.
@Observable final class ProjectIcons {
    /// Those that are here, by id.
    private(set) var here: Set<String> = []
    @ObservationIgnored private var asked: Set<String> = []

    func homeChanged(_ home: HomeView) {
        let wanted = Set(home.sessions.compactMap(\.icon))
        for id in wanted.subtracting(here) where IconFiles.has(id) { here.insert(id) }
        let current = Set(home.devices.filter(\.current).map(\.id))
        for session in home.sessions {
            let device = home.on[session.sessionId]
            guard let id = session.icon, !here.contains(id), IconFiles.file(id) != nil,
                  device.map(current.contains) ?? home.current, asked.insert(id).inserted else { continue }
            Task { await fetch(id, from: device) }
        }
    }

    private func fetch(_ id: String, from device: String?) async {
        guard let data = try? await Model.shared.phone?.projectIcon(device: device, icon: id) else {
            // The next change on Home asks again.
            asked.remove(id)
            return logLine("icons", "\(id) did not come", .warn)
        }
        guard !Model.shared.isUnpaired, IconFiles.keep(data, as: id) else { return }
        withAnimation(.glide) { _ = here.insert(id) }
        logLine("icons", "\(id) came, \(data.count) bytes")
        let used = Set(Model.shared.home.sessions.compactMap(\.icon))
        IconFiles.removeAll(but: used)
        here.formIntersection(used)
        asked.formIntersection(used)
        Model.shared.cards.iconCame()
    }

    func forget() {
        (here, asked) = ([], [])
        IconFiles.removeAll()
    }

    #if DEBUG
    /// One project of the samples has an icon, the other its letter.
    func showDemo(_ home: HomeView) {
        for id in Set(home.sessions.compactMap(\.icon)) {
            let side = CGSize(width: 144, height: 144)
            let picture = UIGraphicsImageRenderer(size: side).pngData { context in
                UIColor(red: 0.1, green: 0.16, blue: 0.36, alpha: 1).setFill()
                context.fill(CGRect(origin: .zero, size: side))
                let look = UIImage.SymbolConfiguration(pointSize: 74, weight: .semibold)
                let mark = UIImage(systemName: "light.beacon.max.fill", withConfiguration: look)?
                    .withTintColor(UIColor(red: 1, green: 0.79, blue: 0.3, alpha: 1))
                if let mark { mark.draw(at: CGPoint(x: (144 - mark.size.width) / 2, y: (144 - mark.size.height) / 2)) }
            }
            if IconFiles.keep(picture, as: id) { here.insert(id) }
        }
    }
    #endif
}
