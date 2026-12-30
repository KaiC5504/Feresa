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
        for name in ["Files", "New session", "Settings"] {
            XCTAssert(app.buttons[name].firstMatch.exists, "VoiceOver has no name for \(name)")
        }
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
    func testANewSessionIsWrittenAndATapOutsideClosesTheKeyboard() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "new", "-name", "Robin"]
        app.launch()
        let greeting = app.staticTexts.matching(NSPredicate(format: "label ENDSWITH ', Robin'")).firstMatch
        XCTAssert(greeting.waitForExistence(timeout: 20), "no greeting")
        XCTAssertFalse(app.keyboards.firstMatch.exists, "the keyboard opened by itself")

        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "new-\(name).png"))
        }
        try picture("empty")
        let field = app.descendants(matching: .any)["Message"].firstMatch
        field.tap()
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 5), "no keyboard")
        try picture("open")
        XCTAssertLessThan(field.frame.maxY, app.keyboards.firstMatch.frame.minY, "the keyboard covers the box")
        XCTAssertGreaterThan(app.keyboards.firstMatch.frame.height, 200, "the simulator does not show its keyboard")
        app.typeText("Keep the order when two uploads fail")
        app.buttons["Worktree"].firstMatch.tap()
        XCTAssert(app.keyboards.firstMatch.exists, "a choice beside the box closed the keyboard")
        app.typeText(", and show it in the list.\n\n" + String(repeating: "Then check it with a long list of files. ", count: 18))
        try picture("long")
        XCTAssert(app.buttons["Send"].firstMatch.isHittable, "a long message covers Send")
        XCTAssert(app.buttons["Project"].firstMatch.isHittable, "a long message covers the project")
        app.coordinate(withNormalizedOffset: .init(dx: 0.6, dy: 0.1)).tap()
        XCTAssert(app.keyboards.firstMatch.waitForNonExistence(timeout: 5), "a tap outside left the keyboard")
        XCTAssert((field.value as? String)?.hasPrefix("Keep the order") == true, "the text is gone")
        try picture("closed")
    }

    @MainActor
    func testATapOutsideTheBoxClosesTheKeyboardInAChat() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "chat"]
        app.launch()
        let field = app.descendants(matching: .any)["Message"].firstMatch
        XCTAssert(field.waitForExistence(timeout: 20), "the chat did not open")
        for (place, y) in [("the chat", 0.3), ("the top", 0.085)] {
            field.tap()
            XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 5), "no keyboard")
            // Beside the words, so that nothing opens.
            app.coordinate(withNormalizedOffset: .init(dx: 0.98, dy: y)).tap()
            XCTAssert(app.keyboards.firstMatch.waitForNonExistence(timeout: 5), "a tap on \(place) left the keyboard")
        }
    }

    @MainActor
    func testATapOnAnotherFieldKeepsTheKeyboard() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "question"]
        app.launch()
        let toChat = app.buttons["Open the chat"].firstMatch
        XCTAssert(toChat.waitForExistence(timeout: 20), "the question did not open")
        toChat.tap()
        let box = app.descendants(matching: .any)["message box"].firstMatch
        XCTAssert(box.waitForExistence(timeout: 5), "the chat did not open")
        box.descendants(matching: .any)["Message"].firstMatch.tap()
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 5), "no keyboard")
        let own = app.descendants(matching: .any)["Type your answer"].firstMatch
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        sleep(1)
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "box-question.png"))
        XCTAssert(own.waitForExistence(timeout: 5) && own.isHittable, "the question's field is not in view")
        own.tap()
        sleep(1)
        XCTAssert(app.keyboards.firstMatch.exists, "the keyboard went")
        app.typeText("Blue")
        XCTAssertEqual(own.value as? String, "Blue")
        box.descendants(matching: .any)["Message"].firstMatch.tap()
        box.descendants(matching: .any)["Model and effort"].firstMatch.tap()
        sleep(1)
        XCTAssert(app.keyboards.firstMatch.exists, "a button in the box closed the keyboard")
    }

    @MainActor
    func testATapOutsideTheSearchClosesTheKeyboardInASheet() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "issues"]
        app.launch()
        let title = app.staticTexts["Start from an issue"].firstMatch
        XCTAssert(title.waitForExistence(timeout: 20), "the sheet did not open")
        app.textFields["Search Lighthouse"].firstMatch.tap()
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 5), "no keyboard")
        title.tap()
        XCTAssert(app.keyboards.firstMatch.waitForNonExistence(timeout: 5), "a tap on the title left the keyboard")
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
