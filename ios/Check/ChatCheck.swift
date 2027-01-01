import CoreGraphics
import XCTest

/// Long chats that arrive late (`ios/App/LateChats.swift`), opened from Home by taps.
/// Run by `scripts/mac.py sim --chats`.
final class ChatCheck: XCTestCase {
    private var app: XCUIApplication!
    private var shots = URL(filePath: "/tmp")

    @MainActor
    private func launch(olderWait: Int = 80, chat: String? = nil) throws {
        shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        app = XCUIApplication()
        app.launchArguments = ["-Screen", "chats", "-OlderWait", "\(olderWait)", "-Times", shots.appending(path: "times.txt").path]
        if let chat { app.launchArguments += ["-Chat", chat] }
        app.launch()
        if chat != nil { return }
        // Home folds its quiet sessions, and shows only the first of them until asked for the rest.
        let fold = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Lighthouse, '")).firstMatch
        XCTAssert(fold.waitForExistence(timeout: 20), "Home did not show")
        fold.tap()
        XCTAssert(row("saved-0").waitForExistence(timeout: 5), "the fold did not open")
        app.buttons.matching(NSPredicate(format: "label MATCHES %@", "Show [0-9]+ more")).firstMatch.tap()
        XCTAssert(row("short-0").waitForExistence(timeout: 5), "Home did not show every chat")
    }

    @MainActor
    func testOpensAtItsEnd() throws {
        try launch()
        let rounds = Int(ProcessInfo.processInfo.environment["ROUNDS"] ?? "") ?? 5
        var bad: [String] = []
        for way in (ProcessInfo.processInfo.environment["WAYS"] ?? "saved late stream tall same busy short").split(separator: " ") {
            for wait in [0, 150] {
                let name = "\(way)-\(wait)"
                var faults: [String] = []
                for round in 1...rounds {
                    open(name)
                    usleep(UInt32(wait + 1_100) * 1000)
                    if let fault = try fault(name, round) { faults.append(fault) }
                    back()
                }
                print("CHATS \(name): \(rounds - faults.count) of \(rounds) at the end \(faults)")
                if !faults.isEmpty { bad.append(name) }
            }
        }
        XCTAssertEqual(bad, [], "these did not open at their end")
    }

    /// An answer that is new and taller than the screen is read from its start.
    @MainActor
    func testOpensAtWhatIsNew() throws {
        try launch()
        var tops: [Int] = []
        for wait in [0, 150, 600] {
            open("new-\(wait)")
            usleep(UInt32(wait + 1_500) * 1000)
            let start = lines("The last reply.").first
            tops.append(start.map { Int($0.at.minY) } ?? -1)
            if start == nil {
                let picture = XCUIScreen.main.screenshot().pngRepresentation
                try picture.write(to: shots.appending(path: "chats-new-\(wait).png"))
            }
            XCTAssert(app.descendants(matching: .any)["New"].firstMatch.exists, "nothing says it is new")
            back()
        }
        print("CHATS new answers began \(tops) points down")
        XCTAssert(tops.allSatisfy { (120..<400).contains($0) }, "did not open where the new answer begins: \(tops)")
    }

    /// As a notification opens it: the chat is there from the app's first frame.
    @MainActor
    func testOpensAtItsEndFromANotification() throws {
        var bad: [String] = []
        for name in ["saved-150", "late-0", "late-150", "tall-150", "busy-150", "short-0"] {
            var faults: [String] = []
            for round in 1...3 {
                try launch(chat: name)
                XCTAssert(app.buttons["Back"].firstMatch.waitForExistence(timeout: 20), "the chat did not open")
                sleep(1)
                if let fault = try fault("told-" + name, round) { faults.append(fault) }
            }
            print("CHATS from a notification, \(name): \(3 - faults.count) of 3 at the end \(faults)")
            if !faults.isEmpty { bad.append(name) }
        }
        XCTAssertEqual(bad, [], "these did not open at their end")
    }

    /// Goes to the top, where older rows come in above, and sees the row it looks at stay where it is.
    @MainActor
    func testOlderRowsDoNotMoveWhatIsRead() throws {
        try launch(olderWait: 3_000)
        open("again-0")
        sleep(1)
        var moves: [String] = []
        for _ in 0..<2 {
            // The status bar takes a page to its top.
            app.coordinate(withNormalizedOffset: .init(dx: 0.15, dy: 0.02)).tap()
            usleep(1_300_000)
            guard let seen = lines("Row ").first else { moves.append("nothing to read"); break }
            sleep(3)
            guard let now = lines(seen.text).first?.at else { moves.append("\(seen.text) left"); break }
            moves.append("\(Int(abs(now.minY - seen.at.minY).rounded()))")
        }
        print("CHATS older rows moved what was read by \(moves) points")
        XCTAssertEqual(moves, ["0", "0"])
    }

    /// With older rows loaded and the reader somewhere among them, the app goes away and comes back. The PC then
    /// sends the last rows alone, a much shorter page than the one that was there.
    @MainActor
    func testIsNotEmptyWhenTheAppComesBack() throws {
        try launch()
        open("again-0")
        sleep(1)
        app.coordinate(withNormalizedOffset: .init(dx: 0.15, dy: 0.02)).tap()
        sleep(3)
        for _ in 0..<5 { app.swipeUp(velocity: 6_000) }
        sleep(1)
        let before = Self.inked(XCUIScreen.main.screenshot())
        XCUIDevice.shared.press(.home)
        sleep(1)
        app.activate()
        sleep(3)
        let picture = XCUIScreen.main.screenshot()
        let after = Self.inked(picture)
        print("CHATS away and back: \(Int(before * 100))% drawn on before, \(Int(after * 100))% after")
        try picture.pngRepresentation.write(to: shots.appending(path: "chats-back.png"))
        XCTAssertGreaterThan(before, 0.08)
        XCTAssertGreaterThan(after, 0.08, "empty once the app is back")
    }

    @MainActor
    func testFollowsAReplyOnlyFromTheEnd() throws {
        try launch()
        open("stream-0")
        sleep(2)
        let first = newest()
        sleep(4)
        let later = newest()
        XCTAssertGreaterThan(later, first, "the reply did not grow in view")
        XCTAssertNil(offTheEnd())
        app.swipeDown()
        app.swipeDown()
        sleep(1)
        let seen = try XCTUnwrap(lines("Row ").first ?? lines("Newest line").first)
        sleep(4)
        let now = lines(seen.text).first?.at
        XCTAssertNotNil(now, "\(seen.text) left the screen by itself")
        print("CHATS followed from line \(first) to \(later); scrolled up, moved by \((now?.minY ?? 0) - seen.at.minY)")
        XCTAssertEqual(now?.minY ?? 0, seen.at.minY, accuracy: 2)
    }

    /// The PC of these chats answers a press after 4 seconds.
    @MainActor
    func testSendNowShowsThatItWasTaken() throws {
        try launch()
        let send = app.buttons["Send now"].firstMatch
        let next = app.staticTexts["Claude reads this next"].firstMatch
        let waits = app.staticTexts["Waiting for its turn"].firstMatch
        func press(_ name: String) throws {
            open(name)
            XCTAssert(waits.waitForExistence(timeout: 5), "\(name) has no message that waits")
            try picture("send-now-\(name)-before")
            send.tap()
            XCTAssert(next.waitForExistence(timeout: 2), "nothing showed at once in \(name)")
            XCTAssertFalse(send.exists || waits.exists, "\(name) still offers Send now")
            try picture("send-now-\(name)-pressed")
        }

        try press("queued-0")
        back()
        open("queued-0")
        XCTAssert(next.waitForExistence(timeout: 5), "forgotten after a visit to Home")
        XCTAssertFalse(send.exists)
        sleep(5)
        XCTAssert(next.exists, "forgotten once the PC took it")
        back()

        try press("queued-150")
        XCTAssert(send.waitForExistence(timeout: 8), "a refused press did not bring the button back")
        XCTAssert(waits.exists)
        XCTAssert(app.staticTexts["Claude is still starting. Try again in a moment."].exists, "no reason shows")
        try picture("send-now-refused")
        back()

        try press("queued-600")
        XCTAssert(send.waitForExistence(timeout: 10), "a message its agent left unread can't be sent again")
        send.tap()
        XCTAssert(next.waitForExistence(timeout: 2), "the second press did nothing")
        back()
        // Its agent ends meanwhile, and the next one already runs.
        sleep(8)
        open("queued-600")
        XCTAssert(waits.waitForExistence(timeout: 5), "it says that Claude has a message that waits")
        XCTAssert(send.exists)
    }

    @MainActor
    private func picture(_ name: String) throws {
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "chats-\(name).png"))
    }

    // MARK: What is on screen

    private struct Line {
        let text: String
        let at: CGRect
    }

    @MainActor
    private func row(_ name: String) -> XCUIElement {
        app.buttons.containing(NSPredicate(format: "label CONTAINS %@", name)).firstMatch
    }

    /// The bar stands over the end of Home and would take the tap.
    @MainActor
    private func open(_ name: String) {
        let row = row(name)
        let bar = app.descendants(matching: .any)["bar"].firstMatch
        func drag(_ from: Double, _ to: Double) {
            app.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: from)).press(
                forDuration: 0.02, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: to)),
                withVelocity: 900, thenHoldForDuration: 0.2)
        }
        for _ in 0..<30 where row.frame.maxY > bar.frame.minY - 20 { drag(0.75, 0.4) }
        for _ in 0..<30 where row.frame.minY < 140 { drag(0.4, 0.75) }
        row.tap()
    }

    @MainActor
    private func back() {
        app.buttons["Back"].firstMatch.tap()
        XCTAssert(row("late-0").waitForExistence(timeout: 10), "Home did not come back")
    }

    /// The texts that begin so and are wholly between the bar and the bottom edge, from the top down.
    @MainActor
    private func lines(_ start: String) -> [Line] {
        guard let all = try? app.snapshot() else { return [] }
        let page = app.frame.inset(by: .init(top: 120, left: 0, bottom: 20, right: 0))
        var found: [Line] = []
        func look(_ element: any XCUIElementSnapshot) {
            if element.label.hasPrefix(start), element.elementType == .staticText || element.elementType == .textView,
               page.contains(element.frame) {
                found.append(Line(text: element.label, at: element.frame))
            }
            element.children.forEach(look)
        }
        look(all)
        return found.sorted { $0.at.minY < $1.at.minY }
    }

    /// What is wrong with the chat as it stands, with a picture of it.
    @MainActor
    private func fault(_ name: String, _ round: Int) throws -> String? {
        // The picture first: asking for elements can make the app lay rows out.
        let picture = XCUIScreen.main.screenshot()
        guard let fault = Self.inked(picture) < 0.08 ? "empty" : offTheEnd() else { return nil }
        try picture.pngRepresentation.write(to: shots.appending(path: "chats-\(name)-\(round).png"))
        return fault
    }

    private func number(_ text: String) -> Int {
        text.split(separator: " ").compactMap { Int($0) }.first ?? 0
    }

    @MainActor
    private func newest() -> Int { lines("Newest line").map { number($0.text) }.max() ?? 0 }

    /// Nil when the chat's last line stands just above the message box.
    @MainActor
    private func offTheEnd() -> String? {
        guard let last = lines("Newest line").last else { return "not at the end" }
        let box = app.descendants(matching: .any)["message box"].firstMatch
        let floor = box.exists ? box.frame.minY : app.frame.maxY
        let above = Int(floor - last.at.maxY)
        return (0..<170).contains(above) ? nil : "\(above) points above the box"
    }

    /// How much of the page between the bar and the message box has anything drawn on it, by lines of pixels.
    private static func inked(_ picture: XCUIScreenshot) -> Double {
        guard let image = picture.image.cgImage else { return 0 }
        let width = 110, height = image.height * width / image.width
        var pixels = [UInt8](repeating: 0, count: width * height)
        let drawn = CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)
        drawn?.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        let page = (height * 15 / 100)..<(height * 88 / 100)
        let inked = page.filter { y in pixels[(y * width)..<((y + 1) * width)].contains { $0 > 70 } }
        return Double(inked.count) / Double(page.count)
    }
}
