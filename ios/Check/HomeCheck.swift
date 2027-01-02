import XCTest

/// Home and its places, a session and its bar, a chat written in and left with a swipe. Run by `scripts/mac.py sim --home`.
final class HomeCheck: XCTestCase {
    /// The app still grows out of its icon when Home's words are there already.
    @MainActor
    private func waitForSize(of app: XCUIApplication) {
        let home = app.buttons["Home"].firstMatch
        for _ in 0..<60 where !home.isHittable || home.frame.width < 44 { usleep(250_000) }
        var before = CGRect.null
        for _ in 0..<20 where home.frame != before {
            before = home.frame
            usleep(250_000)
        }
    }

    /// By the button: in a row with one text only, that text is no element of its own.
    @MainActor
    private func sessionRow(_ session: String, in app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", session)).firstMatch
    }

    @MainActor
    func testThePlacesStayAsTheyWereLeft() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "home"]
        app.launch()
        let title = app.staticTexts["2 need you"].firstMatch
        XCTAssert(title.waitForExistence(timeout: 20), "the title does not say that two wait")
        waitForSize(of: app)
        XCTAssert(app.staticTexts["1 failed, 1 finished, 3 working"].exists, "nothing says what else goes on")
        for name in ["Home", "Files", "Devices", "New session"] {
            let button = app.buttons[name].firstMatch
            XCTAssert(button.isHittable, "\(name) is not there")
            XCTAssertGreaterThanOrEqual(min(button.frame.width, button.frame.height), 44, "\(name) is too small to touch")
        }
        XCTAssertEqual(app.buttons["Home"].firstMatch.value as? String, "2 waiting for you")

        let first = app.staticTexts["Retry failed uploads"].firstMatch, second = app.staticTexts["Move the settings page"].firstMatch
        XCTAssertFalse(second.isHittable, "both cards show at once")
        first.swipeLeft()
        sleep(1)
        XCTAssert(second.isHittable, "a swipe did not bring the second card")

        let place = title.frame
        let row = app.staticTexts["Faster search"].firstMatch
        let rowAt = row.frame.minY
        @MainActor func drag(from: Double, to: Double) {
            app.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: from)).press(
                forDuration: 0.02, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: to)),
                withVelocity: 260, thenHoldForDuration: 0.4)
            XCTAssertEqual(title.frame, place, "the title moved")
        }
        let old = sessionRow("Old logs", in: app)
        XCTAssertFalse(old.exists, "old sessions are not folded away")
        drag(from: 0.7, to: 0.5)
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Harbor, '")).firstMatch.tap()
        XCTAssert(old.waitForExistence(timeout: 5), "the old sessions did not come")
        drag(from: 0.7, to: 0.5)
        XCTAssertLessThan(row.frame.minY, rowAt - 60, "nothing scrolled")
        for _ in 0..<5 { drag(from: 0.7, to: 0.3) }
        let last = app.staticTexts["First sketch"].firstMatch
        XCTAssertLessThan(last.frame.maxY, app.descendants(matching: .any)["bar"].firstMatch.frame.minY, "the bar covers the last session")

        let left = last.frame.minY
        app.buttons["Devices"].firstMatch.tap()
        XCTAssert(app.staticTexts["Notifications"].firstMatch.waitForExistence(timeout: 5), "no settings in Devices")
        app.buttons["Files"].firstMatch.tap()
        XCTAssert(app.buttons["Send"].firstMatch.waitForExistence(timeout: 5), "Files did not show")
        app.buttons["Home"].firstMatch.tap()
        sleep(1)
        XCTAssertEqual(last.frame.minY, left, accuracy: 1, "Home is not where it was left")
        app.buttons["Home"].firstMatch.tap()
        sleep(1)
        XCTAssertEqual(row.frame.minY, rowAt, accuracy: 1, "a press on Home did not go to its top")
    }

    @MainActor
    func testQuietIsArrangedByHand() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "quiet"]
        app.launch()
        @MainActor func project(_ name: String) -> XCUIElement {
            app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", name + ", ")).firstMatch
        }
        @MainActor func session(_ name: String) -> XCUIElement { app.staticTexts[name].firstMatch }
        @MainActor func drag(_ row: XCUIElement, at dx: Double = 0.4, by: Double, hold: TimeInterval = 0.7) {
            let from = row.coordinate(withNormalizedOffset: .init(dx: dx, dy: 0.5))
            from.press(
                forDuration: hold, thenDragTo: from.withOffset(.init(dx: 0, dy: by)), withVelocity: 300, thenHoldForDuration: 0.8)
            sleep(1)
        }
        let light = project("Lighthouse"), harbor = project("Harbor")
        XCTAssert(light.waitForExistence(timeout: 20), "Quiet did not show")
        XCTAssertFalse(app.buttons["Back to newest first"].exists, "nothing is arranged yet")
        waitForSize(of: app)
        XCTAssertLessThan(light.frame.minY, harbor.frame.minY, "the newest is not first at first")
        let above = light.frame.minY
        drag(light, by: 500)
        XCTAssertEqual(harbor.frame.minY, above, accuracy: 1, "a held project did not go below the other")
        XCTAssertEqual(light.frame.minY, harbor.frame.maxY, accuracy: 2, "it did not stay at the card's end")
        XCTAssertFalse(app.buttons["Back"].exists)
        XCTAssertEqual(light.value as? String, "Closed", "letting go opened it")

        light.tap()
        let readme = session("Shorter readme"), table = session("Sort the tide table")
        XCTAssert(readme.waitForExistence(timeout: 5), "a tap does not open it any more")
        let names = ["Shorter readme", "Offline maps", "Faster start", "Moon phases"].filter { session($0).exists }
        XCTAssertGreaterThan(names.count, 2, "its sessions are not there: \(names)")
        XCTAssertFalse(table.exists)
        drag(readme, by: 600)
        XCTAssertGreaterThan(readme.frame.minY, session(names.last ?? "").frame.minY, "a held session did not go below the others")
        XCTAssertFalse(app.buttons["Back"].exists, "letting go opened its chat")

        XCTAssertFalse(app.buttons["Arrange"].exists)
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "quiet-arranged.png"))
        drag(light, by: -300)
        XCTAssertLessThan(light.frame.minY, harbor.frame.minY, "a held open project does not go up")
        XCTAssertLessThan(readme.frame.minY, harbor.frame.minY, "its sessions did not go with it")
        XCTAssertGreaterThan(readme.frame.minY, light.frame.minY)

        app.terminate()
        app.launchArguments = ["-Screen", "quiet", "-KeepOrder", "YES"]
        app.launch()
        XCTAssert(light.waitForExistence(timeout: 20))
        light.tap()
        XCTAssert(readme.waitForExistence(timeout: 5))
        XCTAssertGreaterThan(readme.frame.minY, session(names.last ?? "").frame.minY, "the order is gone after a restart")
        let back = app.buttons["Back to newest first"].firstMatch
        back.tap()
        XCTAssert(back.waitForNonExistence(timeout: 5), "it stays although there is no own order any more")
        sleep(1)
        XCTAssertLessThan(readme.frame.minY, session(names.last ?? "").frame.minY, "the newest is not first again")

        harbor.tap()
        let font = session("Try another font"), sketch = session("First sketch")
        XCTAssert(font.waitForExistence(timeout: 5))
        sleep(1)
        XCTAssertGreaterThan(sketch.frame.maxY, app.frame.height - 100, "the list is too short to scroll")
        // Above the bar, and low enough that a drag here scrolls.
        let low = app.frame.height - 120
        let missing = font.frame.maxY + 40 - low
        if missing > 0 {
            let from = app.coordinate(withNormalizedOffset: .zero).withOffset(.init(dx: font.frame.midX, dy: low))
            from.press(
                forDuration: 0.05, thenDragTo: from.withOffset(.init(dx: 0, dy: -missing - 10)), withVelocity: 200,
                thenHoldForDuration: 0.3)
            sleep(1)
        }
        let line = harbor.frame.minY
        let inside = [font, table, session("Dark icons"), session("Names of the piers"), session("Export as CSV")].filter(\.exists)
        let places = inside.map(\.frame.minY)
        XCTAssertLessThan(font.frame.maxY, low, "no session is that low")
        app.coordinate(withNormalizedOffset: .zero).withOffset(.init(dx: font.frame.midX, dy: low)).press(forDuration: 2)
        sleep(1)
        XCTAssertFalse(app.buttons["Back"].exists, "what was held is no row that can be lifted")
        XCTAssertEqual(harbor.frame.minY, line, accuracy: 1, "the page ran off under a finger that only held a row")
        XCTAssertEqual(inside.map(\.frame.minY), places, "a row that was only held has moved")
        font.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: 0.5)).press(
            forDuration: 0.7, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.4, dy: 0.97)), withVelocity: 300,
            thenHoldForDuration: 2)
        sleep(1)
        XCTAssertLessThan(harbor.frame.minY, line - 50, "the page did not scroll under a finger at its end")
        XCTAssertGreaterThan(font.frame.minY, sketch.frame.minY, "it did not go below those that were out of sight")
        XCTAssertLessThan(font.frame.maxY, app.buttons["Home"].firstMatch.frame.minY, "it was put down under the bar")
        font.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: 0.5)).press(
            forDuration: 0.7, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.4, dy: 0.02)), withVelocity: 300,
            thenHoldForDuration: 3)
        sleep(1)
        XCTAssertLessThan(font.frame.minY, table.frame.minY, "it did not come back up")
        XCTAssertGreaterThan(font.frame.minY, harbor.frame.maxY, "a session left its project")

        app.swipeUp(velocity: .fast)
        sleep(1)
        XCTAssert(harbor.isHittable, "its line is not in view at the page's end")
        let end = harbor.frame.minY
        harbor.press(forDuration: 2)
        sleep(1)
        XCTAssertEqual(harbor.frame.minY, end, accuracy: 2, "the page moved as an open project was held")
        XCTAssertLessThan(light.frame.minY, harbor.frame.minY, "an open project that was only held has moved")
    }

    @MainActor
    func testWhatWaitsHasAGroupOfItsOwn() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "waiting"]
        app.launch()
        @MainActor func row(_ session: String) -> XCUIElement {
            app.buttons.matching(NSPredicate(format: "label CONTAINS %@", session)).firstMatch
        }
        let title = app.staticTexts["Waiting"].firstMatch
        XCTAssert(title.waitForExistence(timeout: 20), "nothing says what waits")
        waitForSize(of: app)
        XCTAssert(app.staticTexts["3 working, 3 waiting"].exists, "what waits counts as work")
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "waiting.png"))
        XCTAssertGreaterThan(title.frame.minY, row("Tide warnings").frame.maxY - 1, "not below what works")
        XCTAssertLessThan(row("Ferry times").frame.maxY, app.staticTexts["Quiet"].firstMatch.frame.minY, "not above Quiet")
        for (session, line, project) in [
            ("Retry failed uploads", "Waits for the checks of #43", "Lighthouse"),
            ("New berth plan", "Waits for Measure every page", "Harbor"), ("Ferry times", "Waits until ", "Lighthouse"),
        ] {
            let label = row(session).label
            XCTAssertGreaterThan(row(session).frame.minY, title.frame.minY, "\(session) is not in the group")
            XCTAssert(label.hasPrefix("Waiting, "), "it does not say how it stands: \(label)")
            XCTAssert(label.contains(line) && label.contains(project), "it does not say what for, or its project: \(label)")
            XCTAssertEqual(row(session).frame.height, row("Tide warnings").frame.height, accuracy: 1, "its line takes two")
        }
        XCTAssert(row("Tide warnings").label.hasPrefix("Running, "), row("Tide warnings").label)

        row("Retry failed uploads").tap()
        XCTAssert(app.buttons["Back"].firstMatch.waitForExistence(timeout: 5), "its chat did not open")
        let header = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Waiting' AND label CONTAINS 'Retry failed uploads'")).firstMatch
        XCTAssert(header.waitForExistence(timeout: 5), "its chat says that it works")
        sleep(1)
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "waiting-chat.png"))

        app.terminate()
        app.launchArguments = ["-Screen", "waitingoff"]
        app.launch()
        XCTAssert(title.waitForExistence(timeout: 20))
        XCTAssert(app.staticTexts["2 working, 2 waiting"].waitForExistence(timeout: 5), "what is on a device that is off counts")
        let off = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Travel laptop is off'")).firstMatch
        for _ in 0..<3 where !off.isHittable { app.swipeUp() }
        off.tap()
        let berths = row("New berth plan")
        XCTAssert(berths.waitForExistence(timeout: 5))
        XCTAssertFalse(berths.label.contains("Wait"), "it waits although its device is off: \(berths.label)")
        XCTAssert(berths.label.contains("Harbor"), berths.label)
    }

    @MainActor
    func testTheSessionsOfADeviceThatIsOffFoldBelow() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "home"]
        app.launch()
        let line = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Travel laptop is off'")).firstMatch
        let working = app.staticTexts["New icon set"].firstMatch
        XCTAssert(working.waitForExistence(timeout: 20), "Home did not show")
        XCTAssertFalse(line.exists, "off although it is connected")
        XCTAssert(app.staticTexts["1 failed, 1 finished, 3 working"].exists)

        app.terminate()
        app.launchArguments = ["-Screen", "laptopoff"]
        app.launch()
        XCTAssert(line.waitForExistence(timeout: 20), "nothing says that the laptop is off")
        XCTAssertFalse(working.exists, "its session still shows")
        XCTAssertFalse(app.staticTexts["Harbor"].exists, "its project still shows")
        XCTAssert(app.staticTexts["1 needs you"].exists, "the title counts what can't be answered")
        XCTAssert(app.staticTexts["1 finished, 2 working"].exists, "its sessions still count")
        XCTAssertEqual(app.buttons["Home"].firstMatch.value as? String, "1 waiting for you")
        XCTAssertGreaterThan(line.frame.minY, app.staticTexts["Tide warnings"].firstMatch.frame.maxY, "not below what works")

        app.swipeUp()
        line.tap()
        XCTAssert(working.waitForExistence(timeout: 5), "a tap did not open it")
        XCTAssert(app.staticTexts["Harbor"].firstMatch.exists, "a row does not name its project")
        for _ in 0..<3 where !working.isHittable { app.swipeUp() }
        sleep(1)
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "off-open.png"))
        working.tap()
        XCTAssert(app.buttons["Back"].firstMatch.waitForExistence(timeout: 5), "its chat did not open")
        swipeBack(app)
        line.tap()
        XCTAssert(working.waitForNonExistence(timeout: 5), "a second tap did not close it")

        let asks = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Move the settings page'")).firstMatch
        let waits = "Your answer waits to be sent"
        for (screen, isAnswered) in [("laptopoff", false), ("answeroff", true)] {
            app.terminate()
            app.launchArguments = ["-Screen", screen]
            app.launch()
            XCTAssert(line.waitForExistence(timeout: 20), "nothing says that the laptop is off")
            app.swipeUp()
            line.tap()
            XCTAssert(asks.waitForExistence(timeout: 5), "what it asked about is not among its sessions")
            XCTAssertEqual(asks.label.contains(waits), isAnswered, "\(screen): \(asks.label)")
            XCTAssertEqual(asks.label.contains("Needs you"), !isAnswered, "\(screen): \(asks.label)")
            for _ in 0..<3 where !asks.isHittable { app.swipeUp() }
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "\(screen)-asks.png"))
        }

        app.terminate()
        app.launchArguments = ["-Screen", "home"]
        app.launch()
        XCTAssert(working.waitForExistence(timeout: 20), "its sessions did not go back once it was on")
        XCTAssertFalse(line.exists, "still off although it is connected")

        app.terminate()
        app.launchArguments = ["-Screen", "calm"]
        app.launch()
        XCTAssert(app.staticTexts["Feresa"].waitForExistence(timeout: 20), "the title is not the app's name when nothing waits")
        XCTAssert(app.staticTexts["3 working"].exists)
        XCTAssert(app.staticTexts["Lighthouse"].firstMatch.exists, "a row does not name its project")
        let does = NSPredicate(format: "label CONTAINS 'Write the tests' OR label CONTAINS 'Running the tests'")
        XCTAssertFalse(app.staticTexts.matching(does).firstMatch.exists, "a row says what Claude does")

        app.terminate()
        app.launchArguments = ["-Screen", "unsent"]
        app.launch()
        XCTAssert(app.buttons["Back"].firstMatch.waitForExistence(timeout: 20), "the chat did not open")
        swipeBack(app)
        XCTAssert(app.staticTexts["1 not sent"].waitForExistence(timeout: 5), "the title does not say that a message was refused")

        app.terminate()
        app.launchArguments = ["-Screen", "away"]
        app.launch()
        XCTAssert(app.staticTexts["Faster search"].firstMatch.waitForExistence(timeout: 20), "closed although all are off")
        XCTAssertFalse(app.staticTexts.matching(NSPredicate(format: "label ENDSWITH ' working'")).firstMatch.exists)
    }

    /// The real card and island, which only iOS draws, as pictures to look at.
    @MainActor
    func testTheCardIsOnTheLockScreenAndInTheIsland() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        @MainActor func shoot(_ name: String) throws {
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: name + ".png"))
        }
        for screen in ["cardworking", "card"] {
            let app = XCUIApplication()
            app.launchArguments = ["-Screen", screen]
            app.launch()
            XCTAssert(app.buttons["Home"].firstMatch.waitForExistence(timeout: 20), "Home did not show")
            sleep(2)
            XCUIDevice.shared.press(.home)
            sleep(3)
            try shoot("\(screen)-island")
            system.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: 0.033)).press(forDuration: 1.2)
            sleep(2)
            try shoot("\(screen)-open")
            XCUIDevice.shared.press(.home)
            sleep(2)
            XCUIDevice.shared.perform(NSSelectorFromString("pressLockButton"))
            sleep(2)
            XCUIDevice.shared.press(.home)
            sleep(3)
            try shoot("\(screen)-lock")
            let words = screen == "card" ? "Wants to run a command" : "Faster search"
            let there = system.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", words)).firstMatch
            XCTAssert(there.waitForExistence(timeout: 5), "\(screen): the lock screen has no card that says \(words)")
            for hidden in ["cargo test", "Allow once"] {
                XCTAssertFalse(
                    system.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", hidden)).firstMatch.exists,
                    "\(screen): the lock screen says \(hidden)")
            }
            XCUIDevice.shared.press(.home)
            sleep(2)
        }
    }

    @MainActor
    func testWhatWaitsComesUpOnce() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "waits"]
        app.launch()
        let sheet = app.descendants(matching: .any)["waits"].firstMatch
        XCTAssert(sheet.waitForExistence(timeout: 20), "nothing came up")
        for name in ["Retry failed uploads", "Move the settings page"] {
            XCTAssert(sheet.staticTexts[name].waitForExistence(timeout: 5), "\(name) did not come up")
            // It takes no press until it has come to rest.
            sleep(1)
            for button in ["Allow", "Deny"] {
                XCTAssertGreaterThanOrEqual(sheet.buttons[button].frame.height, 50)
                XCTAssert(sheet.buttons[button].isHittable)
            }
            let title = sheet.staticTexts[name]
            title.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: 0.5)).press(
                forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: 0.98)))
            XCTAssert(title.waitForNonExistence(timeout: 5), "a swipe down left it there")
        }
        app.buttons["Devices"].firstMatch.tap()
        XCTAssertFalse(sheet.waitForExistence(timeout: 2), "it came back")
        XCTAssertEqual(app.buttons["Home"].firstMatch.value as? String, "2 waiting for you", "the count went")
    }

    @MainActor
    func testALongCommandScrollsAboveItsButtons() throws {
        for screen in ["held", "heldhome", "heldwaits"] {
            let app = XCUIApplication()
            app.launchArguments = ["-Screen", screen]
            app.launch()
            let command = app.scrollViews["command"].firstMatch
            XCTAssert(command.waitForExistence(timeout: 20), "no command in \(screen)")
            sleep(2)
            let button = app.buttons["Allow once"].firstMatch
            XCTAssert(button.isHittable, "the buttons are out of sight in \(screen)")
            XCTAssertLessThanOrEqual(command.frame.height, 241, "the command is too high in \(screen)")
            let words = command.staticTexts.firstMatch
            XCTAssertGreaterThan(words.frame.height, 500, "the command is cut in \(screen)")
            let (wordsAt, buttonAt) = (words.frame.minY, button.frame.minY)
            XCTAssertGreaterThanOrEqual(wordsAt, command.frame.minY, "the risky part is not in sight in \(screen)")
            @MainActor func drag(from: Double, to: Double) {
                command.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: from)).press(
                    forDuration: 0.02, thenDragTo: command.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: to)))
                sleep(1)
            }
            drag(from: 0.8, to: 0.2)
            XCTAssertLessThan(words.frame.minY, wordsAt - 100, "the command did not scroll in \(screen)")
            XCTAssertEqual(button.frame.minY, buttonAt, accuracy: 1, "the page scrolled along in \(screen)")
            drag(from: 0.1, to: 0.9)
            // At its top a further pull moves the chat, as any list in a list does.
            if screen != "held" { drag(from: 0.1, to: 0.9) }
            XCTAssertEqual(words.frame.minY, wordsAt, accuracy: 1, "the command did not go back to its top in \(screen)")
            XCTAssert(button.isHittable, "going back to the top of the command put it off in \(screen)")
            app.terminate()
        }
    }

    @MainActor
    func testWhatClaudeSaidLeadsAndTheCommandUnfolds() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        for screen in ["helddont", "helddonthome", "helddontwaits"] {
            let app = XCUIApplication()
            app.launchArguments = ["-Screen", screen]
            app.launch()
            let said = app.descendants(matching: .any).matching(
                NSPredicate(format: "label BEGINSWITH %@", "Claude: don't allow it")).firstMatch
            XCTAssert(said.waitForExistence(timeout: 20), "no verdict in \(screen)")
            sleep(2)
            let command = app.scrollViews["command"].firstMatch
            XCTAssertFalse(command.exists, "the command is not folded in \(screen)")
            let fold = app.buttons["The command, and why Feresa held it"].firstMatch
            XCTAssertLessThan(said.frame.minY, fold.frame.minY, "the verdict does not lead in \(screen)")
            XCTAssertEqual(fold.value as? String, "Closed")
            fold.tap()
            XCTAssert(command.waitForExistence(timeout: 5), "the command did not unfold in \(screen)")
            sleep(1)
            XCTAssertEqual(fold.value as? String, "Open")
            XCTAssertLessThanOrEqual(command.frame.height, 241, "the command is too high in \(screen)")
            for button in ["Deny", "Allow once"] {
                XCTAssert(app.buttons[button].firstMatch.isHittable, "\(button) is out of reach in \(screen)")
            }
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "\(screen)-open.png"))
            fold.tap()
            XCTAssert(command.waitForNonExistence(timeout: 5), "the command did not fold again in \(screen)")
            app.terminate()
        }
    }

    @MainActor
    func testTheBarFoldsWhileReadingDown() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "chats", "-Chat", "saved-0"]
        app.launch()
        let bar = app.descendants(matching: .any)["bar"].firstMatch
        XCTAssert(bar.waitForExistence(timeout: 20), "no bar")
        sleep(2)
        let folded = app.buttons["Places"].firstMatch
        let box = app.descendants(matching: .any)["message box"].firstMatch
        let open = box.frame
        @MainActor func drag(from: Double, to: Double) {
            app.coordinate(withNormalizedOffset: .init(dx: 0.02, dy: from)).press(
                forDuration: 0.02, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.02, dy: to)),
                withVelocity: 700, thenHoldForDuration: 0.3)
        }
        XCTAssertFalse(folded.exists, "folded at the end of the chat")
        drag(from: 0.4, to: 0.7)
        drag(from: 0.6, to: 0.5)
        XCTAssertFalse(folded.waitForExistence(timeout: 1), "folded although the end is near")
        for _ in 0..<4 { drag(from: 0.3, to: 0.7) }
        XCTAssertFalse(folded.exists, "folded on the way up")
        drag(from: 0.6, to: 0.35)
        XCTAssert(folded.waitForExistence(timeout: 2), "not folded on the way down")
        sleep(1)
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "bar-folded.png"))
        XCTAssertEqual(folded.frame.width, folded.frame.height, accuracy: 1)
        XCTAssertEqual(folded.frame.midY, box.frame.maxY - 28, accuracy: 1, "the button is not beside the box")
        XCTAssertGreaterThan(box.frame.minY, open.minY + 50, "the box did not come down")
        drag(from: 0.4, to: 0.5)
        XCTAssert(folded.waitForNonExistence(timeout: 2), "still folded on the way up")
        drag(from: 0.6, to: 0.4)
        XCTAssert(folded.waitForExistence(timeout: 2))
        folded.tap()
        XCTAssert(folded.waitForNonExistence(timeout: 2), "a tap did not unfold it")
        for _ in 0..<12 where bar.exists { drag(from: 0.7, to: 0.2) }
        sleep(1)
        XCTAssertFalse(folded.exists, "folded at the end")
        let last = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'Newest line'"))
        XCTAssertLessThan(last.element(boundBy: last.count - 1).frame.maxY, box.frame.minY + 1, "the box covers the last line")
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "bar-end.png"))
    }

    @MainActor
    func testTheChangesOpenOneByOne() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "chat"]
        app.launch()
        let changes = app.buttons["Changes"].firstMatch
        XCTAssert(changes.waitForExistence(timeout: 20), "no bar")
        changes.tap()
        let first = app.buttons.containing(NSPredicate(format: "label CONTAINS 'queue.rs'")).firstMatch
        XCTAssert(first.waitForExistence(timeout: 5), "no files")
        first.tap()
        XCTAssert(app.staticTexts["1 of 4"].waitForExistence(timeout: 5) || app.staticTexts["File 1 of 4"].exists, "the file did not open")
        app.swipeLeft()
        XCTAssert(app.staticTexts["File 2 of 4"].waitForExistence(timeout: 5), "a swipe did not go to the next file")
        swipeEdge(app)
        XCTAssert(changes.waitForExistence(timeout: 5) && changes.isSelected, "back did not go to the files")
        swipeBack(app)
    }

    /// Each is measured in its own moment, so while the box still moves they do not belong together.
    @MainActor
    private func atRest(_ box: XCUIElement, _ button: XCUIElement) -> (box: CGRect, button: CGRect) {
        let end = Date.now + 5
        while true {
            let before = box.frame, inside = button.frame
            if box.frame == before || Date.now > end { return (before, inside) }
        }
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
        let box = app.descendants(matching: .any)["message box"].firstMatch
        for name in ["Add photos or videos", "Stop"] {
            let (row, button) = atRest(box, app.buttons[name].firstMatch)
            print("BOX \(name) \(button.midY - row.midY) points below the middle of \(row.height)")
            XCTAssertEqual(button.midY, row.midY, accuracy: 0.6, "\(name) is not in the middle of the box")
        }
        field.tap()
        try picture("open")
        XCTAssertGreaterThan(field.frame.width, narrow.width + 60, "the text did not get the whole width")
        let low = box.frame.height
        app.typeText("Also keep the order when two uploads fail at the same time, and show it in the list")
        try picture("written")
        XCTAssertGreaterThan(box.frame.height, low + 15, "the box did not grow with its text")
        XCTAssert(app.buttons["Send"].firstMatch.isEnabled)
    }

    @MainActor
    func testAPartOfAMessageIsSelectedAndCopied() throws {
        continueAfterFailure = false
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "select"]
        app.launch()
        let text = app.textViews["select-text"].firstMatch
        let field = app.descendants(matching: .any)["Message"].firstMatch
        @MainActor func words(_ start: String) -> XCUIElement {
            app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", start)).firstMatch
        }
        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "select-\(name).png"))
        }
        @MainActor func select(_ message: XCUIElement, _ name: String) throws {
            XCTAssert(message.waitForExistence(timeout: 20), "no \(name)")
            message.press(forDuration: 1.2)
            let line = app.buttons["Select text"].firstMatch
            XCTAssert(line.waitForExistence(timeout: 5), "the menu of \(name) has no Select text")
            try picture("\(name)-menu")
            let from = Date.now
            line.tap()
            XCTAssert(text.waitForExistence(timeout: 10), "the sheet did not open for \(name)")
            print("HOME \(name) opened after \(Date.now.timeIntervalSince(from)) s")
            try picture(name)
        }
        /// iOS's own menu above a selection, some of which can be behind its arrow.
        @MainActor func choose(_ name: String) {
            let item = app.descendants(matching: .any).matching(
                NSPredicate(format: "label == %@ AND (elementType == %d OR elementType == %d)", name,
                            XCUIElement.ElementType.menuItem.rawValue, XCUIElement.ElementType.button.rawValue)).firstMatch
            let last = app.descendants(matching: .any)["Translate"].firstMatch
            if !item.waitForExistence(timeout: 3), last.exists {
                last.coordinate(withNormalizedOffset: .init(dx: 1, dy: 0.5)).withOffset(.init(dx: 30, dy: 0)).tap()
                try? picture("menu-more")
            }
            XCTAssert(item.waitForExistence(timeout: 5), "no \(name) at the selection")
            item.tap()
        }
        /// What was copied, pasted into the message box: reading the clipboard from here would ask first.
        @MainActor func pasted() -> String {
            app.buttons["Done"].firstMatch.tap()
            XCTAssert(text.waitForNonExistence(timeout: 5), "Done did not close the sheet")
            field.tap()
            field.press(forDuration: 1.2)
            choose("Paste")
            sleep(1)
            let value = field.value as? String ?? ""
            app.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: value.count))
            return value
        }

        try select(words("That is all."), "reply")
        let all = try XCTUnwrap(text.value as? String)
        for part in [
            "Failed uploads are tried again\n\nAn upload was dropped", "• Each try waits longer:\n    • 1 second\n",
            "let wait = Duration::from_secs(1 << tries);\n\nif tries < TRIES {\n    queue.push_later(upload, wait);\n}\n",
            "File\tLines\tState\nqueue.rs\t+38\tdone\n", "\ncargo test -p uploads --test retry\n", "2. Look at the log",
        ] { XCTAssert(all.contains(part), "the sheet lacks \(part)\nIt has \(all)") }
        XCTAssertFalse(all.contains("**") || all.contains("```") || all.contains("\u{FFFC}"), "marks were left in the text")

        let heading = text.coordinate(withNormalizedOffset: .zero)
            .withOffset(.init(dx: 50, dy: app.navigationBars["Select text"].frame.maxY - text.frame.minY + 28))
        heading.doubleTap()
        try picture("word")
        choose("Copy")
        XCTAssertEqual(pasted(), "Failed", "one word was not copied")

        try select(words("That is all."), "reply-again")
        heading.doubleTap()
        choose("Select All")
        try picture("all")
        if !app.descendants(matching: .any)["Copy"].firstMatch.exists { heading.tap() }
        choose("Copy")
        // Too wide for the sheet, which puts its cells below each other.
        let table = [
            ["Setting", "What it does", "Where it is kept"],
            ["TRIES", "How often an upload is tried before it is marked as failed", "uploads/src/settings.rs"],
            ["WAIT", "The first wait, which doubles with each try", "uploads/src/settings.rs"],
        ]
        let copied = all.replacingOccurrences(
            of: table.map { $0.joined(separator: "\n") }.joined(separator: "\n"),
            with: table.map { $0.joined(separator: "\t") }.joined(separator: "\n"))
        XCTAssertNotEqual(copied, all, "the wide table does not have a line for each cell")
        XCTAssertEqual(pasted(), copied, "Select All and Copy did not copy the whole text")

        try select(words("That is all."), "reply-again")
        text.swipeUp(velocity: .fast)
        try picture("all-end")
        app.buttons["Copy all"].firstMatch.tap()
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "select-copied.png"))
        XCTAssertEqual(pasted(), copied, "Copy all did not copy the text")
        app.terminate()

        app.launch()
        let own = words("Why do *failed*")
        XCTAssert(own.waitForExistence(timeout: 20), "no message of the owner's")
        for _ in 0..<8 where !own.isHittable { app.swipeDown() }
        try select(own, "own")
        XCTAssertEqual(text.value as? String, "Why do *failed* uploads vanish?\nThe log is in D:\\Work\\lighthouse\\logs\\uploads.log")
        app.terminate()

        app.launchArguments = ["-Screen", "terminal", "-Lines", "500"]
        app.launch()
        let show = app.buttons["Show all 500 lines"]
        try select(app.staticTexts.matching(NSPredicate(format: "label CONTAINS '500  Compiling'")).firstMatch, "output")
        let output = try XCTUnwrap(text.value as? String)
        XCTAssert(output.contains("\n1  Compiling part 1 of"), "the first line is not there")
        XCTAssert(output.hasSuffix("500  Compiling part 500 of the uploads, with a name long enough to wrap"), "the last line is not there")
        app.buttons["Done"].firstMatch.tap()
        show.tap()
        try select(words("500  Compiling"), "line")
        XCTAssertEqual(text.value as? String, output, "the whole output has another text")
        app.buttons["Done"].firstMatch.tap()
        XCTAssert(app.buttons["Close"].firstMatch.waitForExistence(timeout: 5), "the output closed too")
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
    func testASafeSessionIsDeletedAfterAQuestion() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "bins"]
        app.launch()
        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "bin-\(name).png"))
        }
        @MainActor func bin(_ session: String) -> XCUIElement {
            app.buttons.matching(NSPredicate(format: "label == 'Safe to remove' AND value == %@", session)).firstMatch
        }
        @MainActor func reach(_ row: XCUIElement) {
            let low = app.frame.height - 120
            for _ in 0..<4 where !row.exists || row.frame.maxY > low { app.swipeUp(velocity: .slow) }
            sleep(1)
        }
        let maps = sessionRow("Offline maps", in: app), logs = sessionRow("Old logs", in: app)
        let remove = app.buttons["Delete session"].firstMatch
        XCTAssert(bin("Offline maps").waitForExistence(timeout: 20), "a session that is safe to remove has no bin")
        waitForSize(of: app)
        XCTAssertFalse(bin("Shorter readme").exists, "one that is not safe has a bin")
        let size = bin("Offline maps").frame.size
        XCTAssert(size.width >= 44 && size.height >= 44, "the bin is too small to tap: \(size)")

        reach(maps)
        XCTAssert(maps.exists, "the row is not there to delete")
        bin("Offline maps").tap()
        XCTAssert(remove.waitForExistence(timeout: 5), "the bin asks nothing")
        XCTAssertFalse(app.buttons["Back"].exists, "the bin opened the chat")
        try picture("ask")
        app.buttons["Keep"].firstMatch.tap()
        XCTAssert(remove.waitForNonExistence(timeout: 5))
        XCTAssert(maps.exists, "Keep deleted it")

        bin("Offline maps").tap()
        XCTAssert(remove.waitForExistence(timeout: 5))
        remove.tap()
        XCTAssert(maps.waitForNonExistence(timeout: 5), "a deleted session still shows")
        sleep(2)
        XCTAssertFalse(maps.exists, "a deleted session came back")
        try picture("gone")

        reach(logs)
        bin("Old logs").tap()
        XCTAssert(remove.waitForExistence(timeout: 5))
        remove.tap()
        let why = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Something is still running in it.'")).firstMatch
        XCTAssert(why.waitForExistence(timeout: 10), "nothing says why it was kept")
        try picture("kept")
        app.buttons["OK"].firstMatch.tap()
        XCTAssert(bin("Old logs").waitForExistence(timeout: 5), "a session that was kept did not come back")
        reach(logs)
        logs.tap()
        XCTAssert(app.buttons["Back"].firstMatch.waitForExistence(timeout: 5), "a row with a bin does not open its chat")
    }

    @MainActor
    func testADropdownKeepsTheKeyboard() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        let keyboard = app.keyboards.firstMatch
        let field = app.descendants(matching: .any)["Message"].firstMatch
        let chip = app.buttons["Model and effort"].firstMatch
        let effort = app.descendants(matching: .any).matching(NSPredicate(format: "label == 'Effort' AND value != ''")).firstMatch
        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "pick-\(name).png"))
        }
        @MainActor func start(_ screen: String) {
            app.launchArguments = ["-Screen", screen, "-name", "Robin"]
            app.launch()
            XCTAssert(field.waitForExistence(timeout: 20), "\(screen) did not open")
            field.tap()
            XCTAssert(keyboard.waitForExistence(timeout: 5), "no keyboard")
        }
        @MainActor func closes(_ what: String) {
            app.coordinate(withNormalizedOffset: .init(dx: 0.98, dy: 0.12)).tap()
            XCTAssert(app.buttons["Small"].firstMatch.waitForNonExistence(timeout: 5), "a tap outside did not close \(what)")
            XCTAssert(keyboard.exists, "\(what) closed the keyboard")
        }

        start("chat")
        chip.tap()
        XCTAssert(app.buttons["Small"].firstMatch.waitForExistence(timeout: 5), "the models did not open")
        try picture("chat")
        XCTAssert(keyboard.exists, "opening the models closed the keyboard")
        XCTAssert(app.buttons["Large"].firstMatch.isSelected, "the chosen model has no mark")
        XCTAssertEqual(effort.value as? String, "High")
        closes("the models in a chat")
        app.typeText("Still here")
        XCTAssertEqual(field.value as? String, "Still here", "the field lost the cursor")

        start("new")
        chip.tap()
        XCTAssert(app.buttons["Small"].firstMatch.waitForExistence(timeout: 5), "the models did not open")
        XCTAssertLessThan(effort.frame.maxY, keyboard.frame.minY, "the keyboard covers the effort")
        let place = effort.frame
        effort.coordinate(withNormalizedOffset: .init(dx: 0.9, dy: 0.5)).press(
            forDuration: 0.1, thenDragTo: effort.coordinate(withNormalizedOffset: .init(dx: 0.75, dy: 0.5)))
        XCTAssertEqual(effort.value as? String, "Extra high", "a drag did not set the effort")
        sleep(2)
        try picture("night")
        effort.coordinate(withNormalizedOffset: .init(dx: 0.97, dy: 0.5)).tap()
        XCTAssertEqual(effort.value as? String, "Max", "a tap did not set the effort")
        sleep(2)
        try picture("max")
        effort.coordinate(withNormalizedOffset: .init(dx: 0.97, dy: 0.5)).press(
            forDuration: 0.1, thenDragTo: effort.coordinate(withNormalizedOffset: .init(dx: 0.5, dy: 0.5)))
        XCTAssertEqual(effort.value as? String, "High")
        try picture("new")
        let tiny = app.buttons["Tiny"].firstMatch
        if !tiny.isHittable { app.buttons["Large"].firstMatch.swipeUp() }
        tiny.tap()
        try picture("none")
        XCTAssertEqual(effort.value as? String, "Not with Tiny")
        XCTAssertEqual(effort.frame, place, "the effort moved")
        app.buttons["Large"].firstMatch.tap()
        XCTAssertEqual(effort.value as? String, "High", "the effort was lost on the way back")
        tiny.tap()
        closes("the models on the new session page")
        XCTAssertEqual(chip.value as? String, "Tiny")

        for (name, other) in [("Mode", "Plan first"), ("Device", "Travel laptop"), ("Project", "Notes")] {
            let button = app.buttons[name].firstMatch
            guard button.exists else { continue }
            button.tap()
            let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", other)).firstMatch
            XCTAssert(row.waitForExistence(timeout: 5), "\(name) did not open")
            try picture(name.lowercased())
            row.tap()
            XCTAssert(row.waitForNonExistence(timeout: 5), "\(name) stayed open after a pick")
            XCTAssert(keyboard.exists, "\(name) closed the keyboard")
            XCTAssert((button.value as? String)?.hasPrefix(other) == true, "\(other) was not picked")
        }
        app.buttons["Project"].firstMatch.tap()
        let last = app.buttons["Ship's radio and its channels"].firstMatch
        XCTAssert(last.waitForExistence(timeout: 5), "the projects did not open")
        XCTAssertFalse(last.isHittable, "there is nothing to scroll")
        for _ in 0..<5 where !last.isHittable {
            app.coordinate(withNormalizedOffset: .init(dx: 0.3, dy: 0.4)).press(
                forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.3, dy: 0.15)))
            sleep(1)
        }
        last.tap()
        XCTAssertEqual(app.buttons["Project"].firstMatch.value as? String, "Ship's radio and its channels", "the list does not scroll to its end")
        app.buttons["Project"].firstMatch.tap()
        try picture("project-last")
        let shown = app.frame.divided(atDistance: keyboard.frame.minY, from: .minYEdge).slice
        XCTAssert(shown.contains(last.frame), "the chosen project is not in view: \(last.frame)")
        last.tap()
        XCTAssert(last.waitForNonExistence(timeout: 5), "a tap on the chosen project did not close the list")
    }

    @MainActor
    func testTheChatSheetHasTheSameDropdowns() throws {
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "sheet"]
        app.launch()
        for (name, other) in [("Model", "Small"), ("Effort", "Small"), ("Mode", "Plan first")] {
            let row = app.buttons[name].firstMatch
            XCTAssert(row.waitForExistence(timeout: 20), "no \(name) in the sheet")
            for _ in 0..<5 where !row.isHittable { app.swipeUp() }
            row.tap()
            let choice = app.buttons[other].firstMatch
            XCTAssert(choice.waitForExistence(timeout: 5), "\(name) did not open")
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "pick-sheet-\(name.lowercased()).png"))
            XCTAssert(app.frame.contains(choice.frame), "\(name) goes off the screen")
            app.coordinate(withNormalizedOffset: .init(dx: 0.02, dy: 0.1)).tap()
            XCTAssert(choice.waitForNonExistence(timeout: 5), "a tap outside did not close \(name)")
            XCTAssert(row.exists, "the tap closed the sheet too")
        }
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
    private func swipeEdge(_ app: XCUIApplication) {
        sleep(1)
        app.coordinate(withNormalizedOffset: .init(dx: 0.002, dy: 0.5)).press(
            forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: .init(dx: 0.85, dy: 0.5)))
    }

    @MainActor
    private func swipeBack(_ app: XCUIApplication) {
        swipeEdge(app)
        XCTAssert(app.buttons["Back"].firstMatch.waitForNonExistence(timeout: 5), "the swipe did not go back")
        XCTAssert(app.buttons["Home"].firstMatch.isSelected, "Home is not there")
    }

    @MainActor
    func testACompactionTurnsIntoItsLine() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "compacting", "-Ends", "15"]
        app.launch()
        let card = app.descendants(matching: .any)["Compacting the conversation"].firstMatch
        XCTAssert(card.waitForExistence(timeout: 20), "nothing says that it compacts")
        let place = card.frame
        let line = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Compacted '")).firstMatch
        XCTAssert(line.waitForExistence(timeout: 40), "the finished line did not come")
        XCTAssertFalse(card.exists, "the card stayed beside its finished line")
        sleep(3)
        XCTAssert(line.isHittable, "the finished line is out of sight")
        XCTAssertLessThan(line.frame.height, place.height / 2, "the line kept the card's room")
        XCTAssertGreaterThan(line.frame.minX, place.minX + 20, "the line has no room for its mark")
    }
}
