import FeresaLink
import ImageIO
import SwiftUI
import UIKit

/// What is written in a chat but not sent yet.
struct Written {
    var text = ""
    var photos: [Photo] = []
    var videos: [Video] = []
    var isEmpty: Bool { photos.isEmpty && videos.isEmpty && text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
}

struct Photo: Identifiable {
    let id = UUID()
    let picture: NewPicture
    let image: UIImage

    init?(_ picture: NewPicture) {
        guard let image = UIImage(data: picture.data) else { return nil }
        self.picture = picture
        self.image = image
    }

    /// As big as Claude reads a picture, and drawn anew, which leaves behind where it was taken.
    @concurrent nonisolated static func shrink(_ data: Data) async -> NewPicture? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        var smallest: Data?
        for (side, quality) in [(2048, 0.8), (2048, 0.6), (1600, 0.6), (1200, 0.5)] as [(Int, CGFloat)] {
            let options = [
                kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: side,
            ] as [CFString: Any]
            guard let small = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
                  let jpeg = UIImage(cgImage: small).jpegData(compressionQuality: quality) else { return nil }
            smallest = jpeg
            if jpeg.count <= mostBytes { break }
        }
        return smallest.map { NewPicture(mediaType: "image/jpeg", data: $0) }
    }

    /// Ten of them fit in one message.
    private nonisolated static let mostBytes = 1_000_000
    static let most = 10

    /// Whether another can join what is written.
    static func fit(_ written: Written, loading: Int) -> Bool { room(written, loading: loading) > 0 }
    static func room(_ written: Written, loading: Int) -> Int { most - written.photos.count - written.videos.count - loading }
}

/// A picture in a chat, by where it is.
struct PictureLink: Identifiable, Hashable {
    let thread: String
    let id: String
}

private extension About {
    /// Nil while an agent runs that can have been handed a message.
    var lacksAgent: LacksAgent? { starting ? .starting : canStop ? nil : .atRest }
}

private enum LacksAgent { case starting, atRest }

private extension Row {
    var isQueued: Bool { if case .you(_, _, _, _, true, _, _) = body { true } else { false } }
    /// Its device says that the agent has it, which one with an older Feresa never does.
    var isGiven: Bool { if case .you(_, _, _, _, _, true, _) = body { true } else { false } }
}

extension Model {
    /// Its stills are kept by the message's id, which is made here for that.
    func videos(of written: Written) -> NewVideos? {
        guard !written.videos.isEmpty else { return nil }
        let id = UUID().uuidString.lowercased()
        // In the order the message has them.
        Stills.keep(written.videos.filter { $0.again != nil } + written.videos.filter { $0.file != nil }, for: id)
        return NewVideos(sendId: id, again: written.videos.compactMap(\.again), files: written.videos.compactMap(\.file))
    }

    /// Out of the box and into the chat at once; the library brings it to the PC, once, however long that takes.
    func send(_ thread: String) {
        guard let phone, let mine = written[thread], !mine.isEmpty else { return }
        written[thread] = nil
        chatTrouble[thread] = nil
        rewinds[thread] = nil
        Task {
            // iOS would otherwise pause the app halfway through.
            let time = UIApplication.shared.beginBackgroundTask()
            defer { UIApplication.shared.endBackgroundTask(time) }
            do {
                try await phone.send(
                    threadId: thread, text: mine.text, pictures: mine.photos.map(\.picture), videos: videos(of: mine),
                    withinMs: 25_000)
                feel()
            } catch PhoneError.OutOfReach(let device) {
                if !isInFront, !files.moves(for: thread) {
                    await noteWaiting(thread, for: device ?? name(nil))
                }
            } catch {
                readWaiting(thread)
                // One the library did not take in would be lost with the box.
                if !(waiting[thread] ?? []).contains(where: { $0.refused != nil && $0.text == mine.text }) {
                    if written[thread]?.isEmpty ?? true { written[thread] = mine }
                    chatTrouble[thread] = error.localizedDescription
                }
            }
        }
    }

    /// Brings the PC what waits, within the time iOS leaves an app; the owner hears of what still waits after it.
    @discardableResult
    func deliver() async -> Bool {
        guard let phone else { return false }
        let time = UIApplication.shared.beginBackgroundTask()
        defer { UIApplication.shared.endBackgroundTask(time) }
        if await phone.deliver(withinMs: 25_000) { return true }
        if !isInFront, let left = phone.home().waiting.first(where: { $0.refused == nil && !files.moves(for: $0.threadId) }) {
            await noteWaiting(left.threadId, for: name(device(left.device)))
        }
        return false
    }

    /// `pc` is the device that is to have it, which its session may have left since.
    private func noteWaiting(_ thread: String, for pc: String) async {
        await note(
            "Your message still waits for \(pc)",
            "It is kept on your iPhone and goes when \(pc) is back.",
            thread: thread, item: thread, final: false)
    }

    /// iOS ended the time a video had to go in the background.
    func noteStopped(_ thread: String) async {
        await note(
            "Your video is not all on \(pc(of: thread)) yet",
            "It goes on where it was, with its message, when you next open Feresa.",
            thread: thread, item: thread, final: false)
    }

    func readWaiting(_ thread: String) {
        guard let phone else { return }
        let now = phone.waitingMessages(threadId: thread)
        if now != waiting[thread] ?? [] { waiting[thread] = now }
    }

    /// A message the PC does not have back into its box, or onto the page it started from, in front of what is
    /// written there by now.
    func takeBack(_ message: WaitingMessage, in thread: String) {
        guard let back = phone?.takeBack(sendId: message.sendId) else { return readWaiting(thread) }
        let again = back.again.enumerated().map { Video(again: $1, still: Stills.of(message.sendId, $0).still) }
        guard !back.videos.isEmpty else { return putBack(back, of: message, videos: again, in: thread) }
        Task {
            var videos = again
            for (at, file) in back.videos.enumerated() {
                videos.append(await Video(file, still: Stills.of(message.sendId, again.count + at).still))
            }
            putBack(back, of: message, videos: videos, in: thread)
        }
    }

    private func putBack(_ back: TakenBack, of message: WaitingMessage, videos: [Video], in thread: String) {
        let box = back.picks == nil ? thread : Self.newSession
        var mine = written[box] ?? Written()
        mine.text = mine.text.isEmpty ? back.text : back.text + "\n" + mine.text
        mine.photos = back.pictures.compactMap(Photo.init) + mine.photos
        mine.videos = videos + mine.videos
        if back.picks != nil, let more = written.removeValue(forKey: thread), !more.isEmpty {
            // Written in the chat that now never comes to be.
            mine.text += (more.text.isEmpty ? "" : "\n") + more.text
            mine.photos += more.photos
            mine.videos += more.videos
        }
        written[box] = mine
        readWaiting(thread)
        if let picks = back.picks {
            returnToStart(picks, why: message.refused)
        } else if path.last != .chat(thread: thread) {
            path.append(.chat(thread: thread))
        }
    }

    func discard(_ message: WaitingMessage, in thread: String) {
        let back = phone?.takeBack(sendId: message.sendId)
        for video in back?.videos ?? [] { try? FileManager.default.removeItem(atPath: video.path) }
        let gone = back != nil
        readWaiting(thread)
        // Without its first message there is no chat.
        if gone, message.starts {
            written[thread] = nil
            path.removeAll { $0.isAbout(thread) }
        }
    }

    /// Asks the PC once; what it says against it shows over the message box.
    @discardableResult
    func act(_ thread: String, _ work: (Phone) async throws -> Void) async -> Bool {
        guard let phone else { return false }
        return await attempt(thread) { try await work(phone) }
    }

    private func attempt(_ thread: String, _ work: () async throws -> Void) async -> Bool {
        chatTrouble[thread] = nil
        do {
            try await work()
            return true
        } catch {
            chatTrouble[thread] = error.localizedDescription
            return false
        }
    }

    func stop(_ thread: String) async {
        if await act(thread, { try await $0.stop(threadId: thread) }) { feel() }
    }

    func sendNow(_ item: String, in thread: String) async {
        guard sentNow[thread, default: []].insert(item).inserted else { return }
        pressedNow.insert(item)
        let taken = await attempt(thread) {
            #if DEBUG
            if let lateChats { return try await lateChats.sendNow(thread) }
            #endif
            guard let phone else { throw PhoneError.NotPaired }
            try await phone.sendNow(threadId: thread, itemId: item)
        }
        pressedNow.remove(item)
        if taken { feel() }
        if !taken || chats[thread] == nil { sentNow[thread]?.remove(item) }
    }

    /// While a chat is closed or its device gone, the agent that took them can end without a word here. The next page shows them
    /// as they are.
    func forgetTaken(_ thread: String) {
        guard let sent = sentNow[thread] else { return }
        let still = sent.intersection(pressedNow)
        if still != sent { sentNow[thread] = still }
    }

    /// An agent that ended before it read them leaves them waiting like the others.
    func settleSentNow(_ page: ChatPage, after before: ChatPage?) {
        guard let sent = sentNow[page.threadId] else { return }
        // One that lacked its agent all along can have been pressed since.
        if let lacks = page.about?.lacksAgent, lacks != before?.about?.lacksAgent {
            return sentNow[page.threadId] = nil
        }
        let still = sent.filter { id in page.rows.contains { $0.id == id && $0.isQueued && !$0.isGiven } }
        if still != sent { sentNow[page.threadId] = still }
    }

    /// A small tap in the hand: the PC has it.
    func feel() {
        if isInFront { UIImpactFeedbackGenerator(style: .light).impactOccurred() }
    }

    func changes(_ thread: String) async throws -> [ChangedFile] {
        #if DEBUG
        if let demo { return demo.files }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.changes(threadId: thread)
    }

    func diff(_ thread: String, _ path: String) async throws -> Diff {
        #if DEBUG
        if let demo { return demo.diff }
        #endif
        guard let phone else { throw PhoneError.NotPaired }
        return try await phone.diff(threadId: thread, path: path)
    }

    /// Nil when it can't be had now.
    func picture(_ link: PictureLink) async -> UIImage? {
        if let known = pictures.object(forKey: link.id as NSString) { return known }
        #if DEBUG
        if demo != nil { return Self.demoPicture }
        #endif
        guard let data = try? await phone?.picture(threadId: link.thread, pictureId: link.id),
              let image = await UIImage(data: data)?.byPreparingForDisplay() else { return nil }
        pictures.setObject(image, forKey: link.id as NSString)
        return image
    }

    #if DEBUG
    private static let demoPicture = UIGraphicsImageRenderer(size: CGSize(width: 900, height: 1200)).image { canvas in
        UIColor(Color(hex: 0x24384a)).setFill()
        canvas.fill(CGRect(x: 0, y: 0, width: 900, height: 1200))
        for row in 0..<7 {
            UIColor.white.withAlphaComponent(row == 2 ? 0.5 : 0.14).setFill()
            UIBezierPath(roundedRect: CGRect(x: 70, y: 110 + row * 150, width: 760, height: 96), cornerRadius: 26).fill()
        }
    }
    #endif
}
