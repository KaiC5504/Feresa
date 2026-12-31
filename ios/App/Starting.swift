import FeresaLink
import SwiftUI
import UIKit

/// What the next new session is to run on, kept over leaving the page and closing the app.
struct StartDraft: Codable, Equatable {
    struct Issue: Codable, Equatable {
        let number: UInt32
        let title: String
        let url: String
        /// What it put in front of the text.
        var message = ""
    }

    /// The first one while it is nil or gone.
    var device: String?
    var project: String?
    var worktree = false
    var issue: Issue?
    /// Unlike the owner's last picks on the PC, which hold while these are nil.
    var model: String?
    var effort: String?
    var mode: String?

    private static let key = "start"

    static func saved() -> StartDraft {
        let data = UserDefaults.standard.data(forKey: key)
        return data.flatMap { try? JSONDecoder().decode(StartDraft.self, from: $0) } ?? StartDraft()
    }

    func save() { UserDefaults.standard.set(try? JSONEncoder().encode(self), forKey: Self.key) }
}

extension Written {
    private static let key = "written"

    /// Without its photos, which are too big to keep with every letter.
    static func saved() -> [String: Written] {
        let texts = UserDefaults.standard.dictionary(forKey: key) as? [String: String] ?? [:]
        return texts.mapValues { Written(text: $0) }
    }

    static func save(_ all: [String: Written]) {
        UserDefaults.standard.set(all.mapValues(\.text).filter { !$0.value.isEmpty }, forKey: key)
    }
}

/// The picks of the page as they stand: the draft's own, else the PC's.
struct StartPicks {
    let device: String?
    let options: StartOptions
    let draft: StartDraft

    var project: StartProject? { options.projects.first { $0.id == draft.project } ?? options.projects.first }
    /// Of the project it was picked from, which may no longer be the first one or be there at all.
    var issue: StartDraft.Issue? { project?.hasIssues == true && project?.id == draft.project ? draft.issue : nil }
    var worktree: Bool { project?.isGit == true && (draft.worktree || issue != nil) }
    var model: String? { draft.model ?? options.model }
    var mode: String? { draft.mode ?? options.mode }
    var efforts: [Choice] { options.models.first { $0.id == model }?.efforts ?? [] }
    /// A model picked anew may not take the effort the last one had.
    var effort: String? {
        let wanted = draft.effort ?? options.effort
        return efforts.isEmpty || efforts.contains { $0.id == wanted } ? wanted : nil
    }

    var session: SessionPicks? {
        project.map {
            SessionPicks(
                device: device, projectId: $0.id, project: $0.name, worktree: worktree,
                issue: issue.map { IssueLink(number: $0.number, title: $0.title, url: $0.url) }, model: model,
                effort: effort, mode: mode)
        }
    }
}

extension Model {
    /// Where the text of a new session is kept among what is written in chats.
    static let newSession = "new session"

    /// The device the next session is to run on.
    var startDevice: PairedDevice? { device(startDraft.device) ?? home.devices.first }

    var startPicks: StartPicks? {
        guard let device = startDevice, let options = startOptions[device.id] else { return nil }
        return StartPicks(device: device.id, options: options, draft: startDraft)
    }

    func readStartOptions() async {
        guard let device = startDevice?.id else { return }
        #if DEBUG
        if let demo { return startOptions[device] = demo.start }
        #endif
        guard let phone else { return }
        if startOptions[device] == nil { startOptions[device] = phone.savedStartOptions(device: device) }
        do {
            startOptions[device] = try await phone.startOptions(device: device)
        } catch PhoneError.OutOfReach {
            // The last ones do, and the page says when there are none.
        } catch where startDevice?.id == device {
            chatTrouble[Self.newSession] = error.localizedDescription
        } catch {}
    }

    func issues(of project: String, matching query: String) async throws -> [OpenIssue] {
        #if DEBUG
        if let demo { return demo.issues.filter { query.isEmpty || $0.title.localizedStandardContains(query) } }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.issues(device: startDevice?.id, projectId: project, query: query)
    }

    /// Its message goes in front of the text, in place of that of the issue before.
    func pick(_ issue: OpenIssue?) {
        var mine = written[Self.newSession] ?? Written()
        if let before = startDraft.issue, !before.message.isEmpty, mine.text.hasPrefix(before.message) {
            mine.text = String(mine.text.dropFirst(before.message.count).drop { $0.isNewline })
        }
        if let issue {
            mine.text = mine.text.isEmpty ? issue.message : issue.message + "\n\n" + mine.text
        }
        written[Self.newSession] = mine
        startDraft.issue = issue.map {
            StartDraft.Issue(number: $0.number, title: $0.title, url: $0.url, message: $0.message)
        }
        if issue != nil { startDraft.project = startPicks?.project?.id }
    }

    /// Its projects, models and modes are its own.
    func pick(_ device: PairedDevice) {
        guard device.id != startDevice?.id else { return }
        pick(OpenIssue?.none)
        startDraft = StartDraft(device: device.id, worktree: startDraft.worktree)
        chatTrouble[Self.newSession] = nil
    }

    func pick(_ project: StartProject) {
        if project.id != startPicks?.project?.id { pick(OpenIssue?.none) }
        startDraft.project = project.id
    }

    /// Opens the new chat at once; the library has the PC make its session, now or when it is back.
    func startSession() async {
        guard let phone, let picks = startPicks?.session, let mine = written[Self.newSession], !mine.isEmpty else { return }
        chatTrouble[Self.newSession] = nil
        do {
            let thread = try await phone.start(picks: picks, text: mine.text, pictures: mine.photos.map(\.picture), videos: videos(of: mine))
            written[Self.newSession] = nil
            startDraft = StartDraft(device: picks.device, project: picks.projectId, worktree: startDraft.worktree)
            path = [.chat(thread: thread)]
            Task {
                if await deliver(), waiting[thread]?.contains(where: { $0.refused != nil }) != true { feel() }
            }
        } catch {
            chatTrouble[Self.newSession] = error.localizedDescription
        }
    }

    /// Back on the page as it was, with why, when the PC could not make the session.
    func returnToStart(_ picks: SessionPicks, why: String?) {
        startDraft = StartDraft(
            device: picks.device, project: picks.projectId, worktree: picks.issue == nil ? picks.worktree : startDraft.worktree,
            issue: picks.issue.map { StartDraft.Issue(number: $0.number, title: $0.title, url: $0.url) },
            model: picks.model, effort: picks.effort, mode: picks.mode)
        chatTrouble[Self.newSession] = why
        path = [.newSession]
    }
}
