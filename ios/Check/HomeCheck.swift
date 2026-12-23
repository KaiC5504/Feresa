import XCTest

/// Home scrolled to its end and back, and a chat left with a swipe. Run by `scripts/mac.py sim --home`.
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
        let row = app.buttons.element(boundBy: 2)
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
        XCTAssertEqual(seen, down + down.reversed().dropFirst())
    }

    @MainActor
    func testASwipeFromTheEdgeLeavesAChat() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "chat"]
        app.launch()
        let back = app.buttons["Back"].firstMatch
        XCTAssert(back.waitForExistence(timeout: 20), "the chat did not open")
        sleep(1)
        app.coordinate(withNormalizedOffset: .init(dx: 0.002, dy: 0.5)).press(
            forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.85, dy: 0.5)))
        XCTAssert(back.waitForNonExistence(timeout: 5), "the swipe did not go back")
        XCTAssert(app.staticTexts["Feresa"].firstMatch.isHittable, "Home is not there")
    }
}
