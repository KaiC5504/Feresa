import Foundation

/// The last icon each device had for a project. A PC that has just started names none until it has looked through its
/// projects' folders.
nonisolated struct IconMemory: Codable, Equatable {
    private var ids: [String: [String: String]] = [:]

    init() {}

    var all: Set<String> { Set(ids.values.flatMap(\.values)) }

    mutating func keep(_ id: String, of project: String, on device: String) {
        if !project.isEmpty { ids[device, default: [:]][project] = id }
    }

    mutating func keep(only devices: Set<String>) { ids = ids.filter { devices.contains($0.key) } }

    /// The one to draw: what the device sent, else its last one, else that of the same project on another device.
    func icon(_ sent: String?, of project: String, on device: String?, isHere: (String) -> Bool) -> String? {
        let own = device.flatMap { ids[$0]?[project] }
        let others = ids.sorted { $0.key < $1.key }.compactMap { $0.value[project] }
        return ([sent, own].compactMap(\.self) + others).first(where: isHere)
    }
}
