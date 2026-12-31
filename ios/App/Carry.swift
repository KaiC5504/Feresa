import BackgroundTasks
import FeresaLink

/// Lets files go on moving with the app off the screen, under the progress card iOS shows for that.
final class Carry {
    private var task: BGContinuedProcessingTask?
    private var asked: String?
    /// Everything that moved under this task, as what is through still counts for its progress.
    private var carried: Set<String> = []
    /// iOS or the owner ended it, or iOS would not have it. Not asked for again before the app is next opened.
    private var over = false

    /// iOS gives the app time in the background now.
    var isOn: Bool { task != nil }

    func cameToFront() { over = false }

    func update(_ transfers: [Transfer], gathering: [Gathering]) {
        let open = transfers.filter(\.isOpen)
        guard !open.isEmpty || !gathering.isEmpty else { return stop() }
        carried.formUnion(open.map(\.id))
        let words = Self.words(open, gathering)
        if let task {
            show(transfers.filter { carried.contains($0.id) }, gathering, words, on: task)
        } else if asked == nil, !over, Model.shared.isInFront {
            ask(words)
        }
    }

    /// Nothing is left to move.
    func stop() {
        if let asked { BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: asked) }
        asked = nil
        carried = []
        if task != nil { end(success: true, why: "all through") }
    }

    private func ask(_ words: (title: String, line: String)) {
        // iOS ends the app that registers a name twice, so each task has its own.
        let id = "\(Bundle.main.bundleIdentifier ?? "").files.\(UUID().uuidString)"
        let known = BGTaskScheduler.shared.register(forTaskWithIdentifier: id, using: .main) { [weak self] task in
            self?.begin(task, id)
        }
        do {
            guard known else { throw CocoaError(.featureUnsupported) }
            try BGTaskScheduler.shared.submit(
                BGContinuedProcessingTaskRequest(identifier: id, title: words.title, subtitle: words.line))
            asked = id
        } catch {
            over = true
            logLine("files", "iOS gives no time in the background: \((error as NSError).code)", .warn)
        }
    }

    private func begin(_ given: BGTask, _ id: String) {
        guard asked == id, let given = given as? BGContinuedProcessingTask else {
            return given.setTaskCompleted(success: true)
        }
        asked = nil
        task = given
        given.expirationHandler = { @Sendable [weak self] in
            Task { @MainActor in self?.expired(id) }
        }
        Model.shared.phone?.keepMoving(on: true)
        logLine("files", "background time began, \(carried.count) under way")
        Model.shared.files.carryOn()
    }

    /// iOS does not say whether it was the owner's Cancel; what was under way goes on when Feresa is next opened.
    private func expired(_ id: String) {
        guard task?.identifier == id else { return }
        over = true
        end(success: false, why: "ended by iOS or on its card")
        guard !Model.shared.isInFront else { return }
        for chat in Set(Model.shared.files.transfers.filter(\.isOpen).compactMap(\.chat)) {
            Task { await Model.shared.noteStopped(chat) }
        }
    }

    private func end(success: Bool, why: String) {
        Model.shared.phone?.keepMoving(on: false)
        logLine("files", "background time over: \(why), \(task?.progress.completedUnitCount ?? 0) of \(task?.progress.totalUnitCount ?? 0)")
        task?.setTaskCompleted(success: success)
        task = nil
    }

    private func show(
        _ transfers: [Transfer], _ gathering: [Gathering], _ words: (title: String, line: String),
        on task: BGContinuedProcessingTask
    ) {
        let bytes = transfers.reduce(0) { $0 + $1.bytes }
        if bytes > 0 {
            task.progress.totalUnitCount = Int64(bytes)
            task.progress.completedUnitCount = Int64(min(transfers.reduce(0) { $0 + $1.moved }, bytes))
        } else {
            task.progress.totalUnitCount = Int64(max(1, gathering.reduce(0) { $0 + $1.total }))
            task.progress.completedUnitCount = Int64(gathering.reduce(0) { $0 + $1.done })
        }
        if task.title != words.title || task.subtitle != words.line {
            task.updateTitle(words.title, subtitle: words.line)
        }
    }

    private static func place(of transfers: [Transfer]) -> String {
        let devices = Set(transfers.map(\.device))
        return devices.count > 1 ? "your devices" : Model.shared.name(Model.shared.device(devices.first))
    }

    private static func words(_ open: [Transfer], _ gathering: [Gathering]) -> (title: String, line: String) {
        let moving = open.filter { $0.state == .moving }
        if moving.isEmpty {
            if let first = gathering.first { return (first.title, "\(first.done) of \(first.total)") }
            return ("Waiting for \(place(of: open))", open.count == 1 ? open[0].title : "\(open.count) to go")
        }
        let coming = moving.filter(\.incoming).count
        let place = place(of: moving)
        let title = coming == 0 ? "Sending to \(place)" : coming == moving.count ? "Coming from \(place)" : "To and from \(place)"
        return (title, FileSize.part(moving.reduce(0) { $0 + $1.moved }, of: moving.reduce(0) { $0 + $1.bytes }))
    }
}
