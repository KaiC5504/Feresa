import FeresaLink
import Foundation
import MetricKit
import UIKit

/// Writes a line to the log that goes to the PC by itself. Ids, sizes, times and states only: never what a chat
/// says, a command, a key or a token.
func logLine(_ part: String, _ text: String, _ level: LogLevel = .info) {
    Log.shared.note(part, text, level)
}

@Observable final class Log {
    static let shared = Log()

    var on = UserDefaults.standard.object(forKey: "log") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(on, forKey: "log")
            Common.turn(.log, on: on)
            phone?.keepLog(on: on, version: Self.version)
            if on { note("app", "log turned on", .info) } else { Common.Part.allCases.forEach { _ = Common.take($0) } }
        }
    }

    @ObservationIgnored private var phone: Phone?
    /// Written before there is a phone to keep them.
    @ObservationIgnored private var early: [(part: String, text: String, level: LogLevel, atMs: Int64)] = []
    @ObservationIgnored private let crashes = Crashes()

    private static let version: String = {
        let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? ""
        return "\(AppInfo.this.version) (\(build))"
    }()

    func note(_ part: String, _ text: String, _ level: LogLevel, at date: Date = .now) {
        guard on else { return }
        let atMs = Int64(date.timeIntervalSince1970 * 1000)
        if let phone {
            phone.log(level: level, part: part, text: text, atMs: atMs)
        } else if early.count < 200 {
            early.append((part, text, level, atMs))
        }
    }

    func keep(in phone: Phone?) {
        self.phone = phone
        guard let phone else { return }
        phone.keepLog(on: on, version: Self.version)
        for line in early { phone.log(level: line.level, part: line.part, text: line.text, atMs: line.atMs) }
        early = []
        takeFromExtensions()
    }

    func takeFromExtensions() {
        guard on, let phone else { return }
        for part in Common.Part.allCases {
            for line in Common.take(part) {
                phone.log(level: line.bad ? .warn : .info, part: part.rawValue, text: line.text, atMs: line.atMs)
            }
        }
    }

    // MARK: How the app ends

    private static let inFront = "wasInFront"

    func launched() {
        MXMetricManager.shared.add(crashes)
        var system = utsname()
        uname(&system)
        let model = withUnsafeBytes(of: &system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        note("app", "started on \(model), iOS \(UIDevice.current.systemVersion)", .info)
        if UserDefaults.standard.bool(forKey: Self.inFront) {
            note("crash", "the app ended while it was on screen: it crashed, or something ended it", .error)
        }
        UserDefaults.standard.set(false, forKey: Self.inFront)
    }

    func cameToFront(_ yes: Bool) {
        UserDefaults.standard.set(yes, forKey: Self.inFront)
        note("app", yes ? "came to the front" : "left the front", .info)
    }
}

/// iOS tells of a crash the next time the app runs.
private nonisolated final class Crashes: NSObject, MXMetricManagerSubscriber {
    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        var lines: [(String, LogLevel)] = []
        for payload in payloads {
            for crash in payload.crashDiagnostics ?? [] {
                let numbers = "exception \(crash.exceptionType ?? 0) code \(crash.exceptionCode ?? 0) signal \(crash.signal ?? 0)"
                let build = crash.metaData.applicationBuildVersion
                lines.append(("build \(build) crashed: \(numbers), at \(Self.frames(crash.callStackTree))", .error))
            }
            for hang in payload.hangDiagnostics ?? [] {
                let seconds = hang.hangDuration.converted(to: .seconds).value
                lines.append(("hung for \(seconds) s, at \(Self.frames(hang.callStackTree))", .warn))
            }
        }
        Task { @MainActor in for (text, level) in lines { logLine("crash", text, level) } }
    }

    /// The frames of the thread it is about, as binary and offset, the innermost first.
    private static func frames(_ tree: MXCallStackTree) -> String {
        guard let json = try? JSONSerialization.jsonObject(with: tree.jsonRepresentation()) as? [String: Any],
              let stacks = (json["callStackTree"] as? [String: Any] ?? json)["callStacks"] as? [[String: Any]]
                ?? json["callStacks"] as? [[String: Any]],
              let stack = stacks.first(where: { $0["threadAttributed"] as? Bool == true }) ?? stacks.first
        else { return "an unknown place" }
        var frames: [String] = []
        var next = (stack["callStackRootFrames"] as? [[String: Any]])?.first
        while let frame = next, frames.count < 30 {
            frames.append("\(frame["binaryName"] ?? "?")+\(frame["offsetIntoBinaryTextSegment"] ?? "?")")
            next = (frame["subFrames"] as? [[String: Any]])?.first
        }
        return frames.joined(separator: " ")
    }
}
