import XCTest

/// Home scrolled to its end and back, a chat written in and left with a swipe. Run by `scripts/mac.py sim --home`.
final class HomeCheck: XCTestCase {
    @MainActor
    func testTheTitleStaysAndTheSectionFollows() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "home"]
        app.launch()
        let title = app.staticTexts["Feresa"].firstMatch
        let section = app.descendants(matching: .any)["section"].firstMatch
        XCTAssert(title.waitForExistence(timeout: 20), "Home did not show")
        let more = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Show '")).firstMatch
        let place = title.frame
        let row = app.buttons["Deny"].firstMatch
        let rowAt = row.frame
        var seen = [section.label]

        @MainActor func drag(from: Double, to: Double) {
            app.coordinate(withNormalizedOffset: .init(dx: 0.02, dy: from)).press(
                forDuration: 0.02, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.02, dy: to)),
                withVelocity: 260, thenHoldForDuration: 0.4)
            XCTAssertEqual(title.frame, place, "the title moved")
            if section.label != seen.last { seen.append(section.label) }
        }

        drag(from: 0.75, to: 0.6)
        XCTAssertNotEqual(row.frame, rowAt, "nothing scrolled")
        for _ in 0..<4 { drag(from: 0.8, to: 0.4) }
        if more.exists, more.isHittable { more.tap() }
        for _ in 0..<4 { drag(from: 0.8, to: 0.4) }
        for _ in 0..<9 { drag(from: 0.4, to: 0.85) }
        print("HOME sections: \(seen.joined(separator: ", "))")
        let down = ["Needs you", "Working", "Since you last looked", "Quiet"]
        XCTAssertEqual(Array(seen.prefix(4)), down)
        // A drag can pass a short section whole, so not each of them is met on the way back.
        XCTAssertEqual(seen.last, "Needs you")
    }

    @MainActor
    func testTheMessageBoxMakesRoomForWhatIsWritten() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "chat"]
        app.launch()
        let field = app.descendants(matching: .any)["Message"].firstMatch
        XCTAssert(field.waitForExistence(timeout: 20), "the chat did not open")

        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "box-\(name).png"))
        }
        try picture("empty")
        let narrow = field.frame
        field.tap()
        try picture("open")
        XCTAssertGreaterThan(field.frame.width, narrow.width + 60, "the text did not get the whole width")
        let box = app.descendants(matching: .any)["message box"].firstMatch
        let low = box.frame.height
        app.typeText("Also keep the order when two uploads fail at the same time, and show it in the list")
        try picture("written")
        XCTAssertGreaterThan(box.frame.height, low + 15, "the box did not grow with its text")
        XCTAssert(app.buttons["Send"].firstMatch.isEnabled)
    }

    @MainActor
    func testASwipeFromTheEdgeLeavesAChat() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "chat"]
        app.launch()
        let back = app.buttons["Back"].firstMatch
        XCTAssert(back.waitForExistence(timeout: 20), "the chat did not open")
        swipeBack(app)
    }

    @MainActor
    func testAChatThatTakesAnothersPlaceOpensAndIsLeft() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "chats", "-Chat", "late-0", "-Then", "late-150"]
        app.launch()
        XCTAssert(app.descendants(matching: .any)["late-150"].firstMatch.waitForExistence(timeout: 20), "it did not come")
        let last = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'Newest line'"))
        XCTAssert(last.firstMatch.waitForExistence(timeout: 5), "it did not open")
        swipeBack(app)
    }

    @MainActor
    private func swipeBack(_ app: XCUIApplication) {
        sleep(1)
        app.coordinate(withNormalizedOffset: .init(dx: 0.002, dy: 0.5)).press(
            forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.85, dy: 0.5)))
        XCTAssert(app.buttons["Back"].firstMatch.waitForNonExistence(timeout: 5), "the swipe did not go back")
        XCTAssert(app.staticTexts["Feresa"].firstMatch.isHittable, "Home is not there")
    }
}
