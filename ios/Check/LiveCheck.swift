import XCTest

/// The terminal and the browser of a session, on made-up data (`ios/App/DemoLive.swift`).
/// Run by `scripts/mac.py sim --live`.
final class LiveCheck: XCTestCase {
    private var app: XCUIApplication!

    @MainActor
    private func launch(_ screen: String, _ more: [String] = []) {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = ["-Screen", screen] + more
        app.launch()
    }

    /// What reached the PC, oldest first.
    @MainActor private var acts: [String] {
        let all = app.descendants(matching: .any)["live-acts"].firstMatch
        return all.exists ? all.label.split(separator: "|").map(String.init) : []
    }

    @MainActor
    private func waits(_ what: String, for time: TimeInterval = 5, until there: () -> Bool) {
        let end = Date.now + time
        while Date.now < end {
            if there() { return }
            usleep(100_000)
        }
        XCTFail("\(what): \(acts)")
    }

    @MainActor
    private func keep(_ name: String) throws {
        guard let shots = ProcessInfo.processInfo.environment["SHOTS"] else { return }
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: shots).appending(path: "live-\(name).png"))
    }

    @MainActor
    func testTheTerminalTakesWhatIsTyped() throws {
        launch("terminal")
        let field = app.textFields["Answer it"]
        XCTAssert(field.waitForExistence(timeout: 20), "no field for the command that runs")
        // The chat behind has one too.
        let stop = app.buttons.matching(identifier: "Stop").allElementsBoundByIndex.first { $0.frame.maxY < field.frame.minY && $0.isHittable }
        try XCTUnwrap(stop, "no way to stop it").tap()
        waits("Stop did not press Ctrl and C") { acts.contains("keys <3>") }
        XCTAssert(app.textFields["Type a command"].waitForExistence(timeout: 5), "the command did not end")
        let chip = app.buttons["git status --short"].firstMatch
        // With large text the commands to pick from are wider than the screen.
        drag(from: chip, by: CGVector(dx: -150, dy: 0)) { app.frame.contains(chip.frame) }
        chip.tap()
        waits("the keyboard did not come up") { app.keyboards.count > 0 }
        app.typeText(" \"it's\" --x")
        // Its last line, above the commands to pick from.
        let newest = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "http://localhost:5173/")).firstMatch
        waits("the newest command is not in view") { newest.exists && newest.frame.maxY <= chip.frame.minY + 1 && newest.isHittable }
        try keep("typing")
        app.buttons["Send"].firstMatch.tap()
        // Straight quotes and two dashes: iOS would have made others of them.
        waits("the command did not arrive as typed") { acts.contains("keys git status --short \"it's\" --x<13>") }
    }

    @MainActor
    func testAHalfTypedCommandStaysWithItsTerminal() throws {
        launch("terminal")
        let field = app.textFields["Answer it"]
        XCTAssert(field.waitForExistence(timeout: 20), "no field")
        field.tap()
        app.typeText("half")
        app.buttons["Terminal 2, harbor"].firstMatch.tap()
        let other = app.textFields["Type a command"]
        XCTAssert(other.waitForExistence(timeout: 5), "the other terminal did not come")
        XCTAssertNotEqual(other.value as? String, "half", "it went to another terminal")
        app.buttons["Terminal 1"].firstMatch.tap()
        XCTAssert(field.waitForExistence(timeout: 5), "the first terminal did not come back")
        XCTAssertEqual(field.value as? String, "half", "it was lost")
        field.tap()
        app.typeText(" unplugged\n")
        XCTAssert(app.staticTexts["Studio can't be reached right now."].waitForExistence(timeout: 5), "nothing says it failed")
        waits("what did not arrive was not put back") { field.value as? String == "half unplugged" }
    }

    @MainActor
    func testThePageComesBackFromBehindAnother() throws {
        launch("taken", ["-Cover", "1"])
        XCTAssert(app.buttons["Back"].firstMatch.waitForExistence(timeout: 20), "nothing came over it")
        sleep(1)
        app.buttons["Back"].firstMatch.tap()
        let page = app.images.matching(NSPredicate(format: "label BEGINSWITH %@", "The page")).firstMatch
        XCTAssert(page.waitForExistence(timeout: 5), "the page did not come back")
        waits("the PC was not asked again") { acts.filter { $0.hasPrefix("look") }.count == 2 }
    }

    @MainActor
    func testEveryLineCanBeSeen() throws {
        launch("terminal", ["-Lines", "500"])
        let all = app.buttons["Show all 500 lines"]
        XCTAssert(all.waitForExistence(timeout: 20), "a long output is not folded")
        XCTAssert(!line(1).exists, "the first line shows in the card")
        // The card stands at its end, which can leave its top behind the row of terminals, and the tap goes to that row.
        let row = app.buttons["New terminal"].firstMatch
        drag(from: app, by: CGVector(dx: 0, dy: 100)) { all.frame.minY >= row.frame.maxY }
        all.tap()
        waits("it does not open at its end") { line(500).exists && app.frame.contains(line(500).frame) }
        try keep("output")
        XCTAssert(!line(1).exists, "lines out of sight are built")
        // How many lines a swipe passes depends on the size of the text and the screen.
        var before = Int.max
        while !line(1).exists, let now = firstLine, now < before {
            before = now
            app.swipeDown(velocity: .fast)
        }
        XCTAssert(line(1).exists, "the first line cannot be reached")
        try keep("output-top")
    }

    /// The first line that is built of an output that is open.
    @MainActor private var firstLine: Int? {
        let lines = app.staticTexts.matching(NSPredicate(format: "label MATCHES %@", "[0-9]+  Compiling [^\n]*"))
        return lines.allElementsBoundByIndex.compactMap { Int($0.label.prefix { $0.isNumber }) }.min()
    }

    /// Slowly, so that it stays where the finger leaves it.
    @MainActor
    private func drag(from place: XCUIElement, by way: CGVector, until there: () -> Bool) {
        let from = app.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: app.frame.midX + (way.dx < 0 ? 75 : 0), dy: place.frame.midY))
        for _ in 0..<10 where !there() {
            from.press(forDuration: 0.02, thenDragTo: from.withOffset(way), withVelocity: 260, thenHoldForDuration: 0.3)
        }
    }

    @MainActor
    private func line(_ number: Int) -> XCUIElement {
        app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "\(number)  Compiling")).firstMatch
    }

    @MainActor
    func testAProgramOnTheWholeScreenTakesKeys() throws {
        launch("fullscreen")
        XCTAssert(app.buttons["Escape"].waitForExistence(timeout: 20), "no keys")
        for key in ["Escape", "Tab", "Up"] { app.buttons[key].tap() }
        waits("the keys did not arrive in order") { acts.suffix(3) == ["keys <27>", "keys <9>", "keys <27>[A"] }
        app.descendants(matching: .any)["The terminal's screen"].firstMatch.tap()
        waits("the keyboard did not come up") { app.keyboards.count > 0 }
        app.buttons["Control"].tap()
        app.typeText("c")
        waits("Ctrl did not hold for the next key") { acts.last == "keys <3>" }
        app.typeText("q")
        waits("Ctrl held for two") { acts.last == "keys q" }
        app.typeText(XCUIKeyboardKey.delete.rawValue)
        waits("nothing was deleted") { acts.last == "keys <127>" }
        try keep("fullscreen")
        app.descendants(matching: .any)["The terminal's screen"].firstMatch.pinch(withScale: 2, velocity: 2)
        app.descendants(matching: .any)["The terminal's screen"].firstMatch.swipeDown()
        try keep("fullscreen-large")
    }

    @MainActor
    func testNothingOpenSaysWhatToDo() throws {
        launch("terminal", ["-Terminals", "none"])
        XCTAssert(app.buttons["Open a terminal"].waitForExistence(timeout: 20), "no way to open a terminal")
        try keep("no-terminal")
        app.buttons["Open a terminal"].tap()
        XCTAssert(app.textFields["Type a command"].waitForExistence(timeout: 5), "none opened")
        launch("browser", ["-Pages", "none"])
        XCTAssert(app.staticTexts["No page open"].waitForExistence(timeout: 20), "nothing says that no page is open")
        try keep("no-page")
        launch("browser", ["-Pages", "closed"])
        XCTAssert(app.staticTexts["Feresa's window is closed"].waitForExistence(timeout: 20), "nothing says that the window is closed")
        try keep("closed")
    }

    @MainActor
    func testThePageFollowsTheFinger() throws {
        launch("taken")
        let page = app.images.matching(NSPredicate(format: "label BEGINSWITH %@", "The page")).firstMatch
        XCTAssert(page.waitForExistence(timeout: 20), "no page")
        waits("the PC was not told the size") { acts.contains { $0.hasPrefix("look \(Int(page.frame.width))x\(Int(page.frame.height))@") } }

        func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
            page.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
        }
        at(180, 400).tap()
        waits("the tap went elsewhere") {
            guard let tap = acts.last(where: { $0.hasPrefix("tap ") }) else { return false }
            let place = tap.dropFirst(4).split(separator: ",").compactMap { Int($0) }
            return place.count == 2 && abs(place[0] - 180) <= 1 && abs(place[1] - 400) <= 1
        }

        at(180, 196).tap()
        waits("the keyboard did not come up for the field") { app.keyboards.count > 0 }
        app.typeText("harbor")
        app.typeText(XCUIKeyboardKey.delete.rawValue)
        waits("the letters did not arrive") {
            acts.filter { $0.hasPrefix("type ") }.map { $0.dropFirst(5) }.joined() == "harbor" && acts.last == "press backspace"
        }
        try keep("page-typing")
        app.typeText("\n")
        waits("Return did not arrive") { acts.last { !$0.hasPrefix("look") } == "press enter" }
        waits("the keyboard stayed after the field went") { app.keyboards.count == 0 }

        at(200, 520).press(forDuration: 0.05, thenDragTo: at(200, 220))
        waits("the drag did not scroll the page") { acts.last == "scroll" }
        try keep("page-scrolled")

        at(2, 400).press(forDuration: 0.05, thenDragTo: at(220, 400))
        waits("the swipe from the edge did not go back") { acts.contains("back") }
        XCTAssert(page.exists, "the swipe left the session")
        let right = page.frame.width - 2
        at(right, 400).press(forDuration: 0.05, thenDragTo: at(right - 220, 400))
        waits("the swipe from the other edge did not go forward") { acts.contains("forward") }

        page.pinch(withScale: 2.5, velocity: 2)
        try keep("page-large")
    }

    @MainActor
    func testClaudeKeepsThePageUntilItIsTaken() throws {
        launch("browser")
        let take = app.buttons["Take over"]
        XCTAssert(take.waitForExistence(timeout: 20), "nothing says Claude is here")
        let page = app.images.matching(NSPredicate(format: "label BEGINSWITH %@", "The page")).firstMatch
        page.tap()
        page.swipeUp()
        sleep(1)
        XCTAssert(!acts.contains { $0.hasPrefix("tap") || $0 == "scroll" }, "a touch went to Claude's page: \(acts)")
        take.tap()
        XCTAssert(app.buttons["Give back"].waitForExistence(timeout: 5), "it was not taken over")
        page.tap()
        waits("a touch does nothing on a page of the owner's own") { acts.contains { $0.hasPrefix("tap") } }

        app.buttons["Address"].tap()
        waits("the keyboard did not come up for the address") { app.keyboards.count > 0 }
        app.typeText("localhost:8080/shop\n")
        waits("the address did not arrive") { acts.contains("go http://localhost:8080/shop") }

        app.buttons["Pages"].tap()
        XCTAssert(app.buttons["New page"].waitForExistence(timeout: 5), "no list of the pages")
        try keep("pages")
        app.buttons["New page"].tap()
        waits("the keyboard did not come up for a new page") { app.keyboards.count > 0 }
        app.typeText("example.com\n")
        waits("no page was opened") { acts.contains("open https://example.com") }
    }

    @MainActor
    func testWhatAPageAsksIsAnswered() throws {
        for (kind, press, answer) in [("alert", "OK", "yes"), ("confirm", "Cancel", "no"), ("list", "1 hour", "pick 2")] {
            launch("taken", ["-Ask", kind])
            let button = app.buttons[press].firstMatch
            XCTAssert(button.waitForExistence(timeout: 20), "nothing came up for \(kind)")
            sleep(1)
            try keep("ask-\(kind)")
            button.tap()
            waits("the answer to \(kind) did not arrive") { acts.last == "answer ask-1 \(answer)" }
            waits("it did not go") { !button.exists }
            sleep(1)
            XCTAssertEqual(acts.filter { $0.hasPrefix("answer") }.count, 1, "\(kind) was answered twice")
            XCTAssertEqual(acts.filter { $0.hasPrefix("look") }.count, 1, "the page was left for \(kind)")
        }
    }

    @MainActor
    func testAPickCanBringAQuestion() throws {
        launch("taken", ["-Ask", "sure"])
        let hour = app.buttons["1 hour"].firstMatch
        XCTAssert(hour.waitForExistence(timeout: 20), "no list")
        sleep(1)
        hour.tap()
        XCTAssert(app.staticTexts["Are you sure?"].waitForExistence(timeout: 10), "the question did not come after the list")
        sleep(1)
        try keep("ask-sure")
        app.buttons["OK"].tap()
        waits("the answer did not arrive") { acts.last == "answer ask-2 yes" }
        waits("the question did not go") { !app.staticTexts["Are you sure?"].exists }
    }

    @MainActor
    func testWhatAPageAsksCanBeWritten() throws {
        launch("taken", ["-Ask", "prompt"])
        let name = app.textFields["A name for this upload"]
        XCTAssert(name.waitForExistence(timeout: 20), "no field")
        XCTAssertEqual(name.value as? String, "Harbor", "it does not hold what the page put there")
        waits("the keyboard did not come up") { app.keyboards.count > 0 }
        app.typeText(" two")
        try keep("ask-prompt")
        app.buttons["OK"].tap()
        waits("the text did not arrive") { acts.last == "answer ask-1 text Harbor two" }

        launch("taken", ["-Ask", "signin"])
        XCTAssert(app.secureTextFields["Password"].waitForExistence(timeout: 20), "no field for the password")
        app.textFields["User name"].tap()
        app.typeText("mia")
        app.secureTextFields["Password"].tap()
        app.typeText("open sesame")
        try keep("ask-signin")
        app.buttons["Sign in"].tap()
        waits("the sign-in did not arrive") { acts.last == "answer ask-1 sign in mia open sesame" }
    }

    @MainActor
    func testALongListIsSearchedAndASheetPutAwaySaysNo() throws {
        launch("taken", ["-Ask", "long"])
        let search = app.textFields["Search"]
        XCTAssert(search.waitForExistence(timeout: 20), "no search in a long list")
        let chosen = app.buttons.matching(NSPredicate(format: "label ENDSWITH %@", " 51")).firstMatch
        waits("it does not open at what is chosen") { chosen.exists && chosen.isHittable }
        try keep("ask-long")
        search.tap()
        app.typeText(" 77")
        let found = app.buttons.matching(NSPredicate(format: "label ENDSWITH %@", " 77")).firstMatch
        sleep(1)
        try keep("ask-long-typed")
        waits("the search found nothing") { found.exists && found.isHittable && !chosen.exists }
        try keep("ask-long-search")
        sleep(1)
        XCTAssertEqual(acts.filter { $0.hasPrefix("look") }.count, 1, "the page was laid out anew for the keyboard")
        found.tap()
        waits("the pick did not arrive") { acts.last == "answer ask-1 pick 76" }

        launch("taken", ["-Ask", "files"])
        XCTAssert(app.buttons["Photos"].waitForExistence(timeout: 20), "no way to the photos")
        XCTAssert(app.buttons["Files"].exists, "no way to the files")
        sleep(1)
        try keep("ask-files")
        let top = app.staticTexts["Choose files"].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        top.press(forDuration: 0.05, thenDragTo: top.withOffset(CGVector(dx: 0, dy: 500)))
        waits("putting it away was not told") { acts.last == "answer ask-1 no" }
    }

    /// Opens what the page asks, and waits until it has come up.
    @MainActor
    private func asks(_ kind: String, for what: String) throws {
        launch("taken", ["-Ask", kind])
        XCTAssert(app.buttons[what].firstMatch.waitForExistence(timeout: 20), "nothing came up for \(kind)")
        sleep(1)
        try keep("ask-\(kind)")
    }

    @MainActor
    func testSeveralAreTicked() throws {
        try asks("several", for: "Done")
        for name in ["New files", "Finished uploads", "Failed uploads"] { app.buttons[name].firstMatch.tap() }
        XCTAssert(app.buttons["New files"].firstMatch.isSelected, "the tick is not told")
        XCTAssertFalse(app.buttons["Finished uploads"].firstMatch.isSelected, "it is still ticked")
        XCTAssertFalse(acts.contains { $0.hasPrefix("answer") }, "a tick was an answer")
        try keep("ask-several-ticked")
        app.buttons["Done"].tap()
        waits("the ticks did not arrive") { acts.last == "answer ask-1 picks 1 2" }

        try asks("manyseveral", for: "Done")
        app.textFields["Search"].tap()
        app.typeText("Country 39")
        let found = app.buttons["Country 39"].firstMatch
        waits("the search found nothing") { found.exists && found.isHittable && !app.buttons["Country 2"].exists }
        found.tap()
        try keep("ask-manyseveral-search")
        // The keyboard has one of that name too.
        func done() -> XCUIElement? { app.buttons.matching(identifier: "Done").allElementsBoundByIndex.first { $0.frame.width > 200 && $0.isHittable } }
        waits("Done is out of reach while the keyboard is up") { done() != nil }
        done()?.tap()
        waits("a tick that the search hid was lost") { acts.last == "answer ask-1 picks 1 38" }
    }

    @MainActor
    func testADateIsPicked() throws {
        try asks("date", for: "Done")
        func day(_ number: Int) -> XCUIElement {
            app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@ AND label CONTAINS 'January'", " \(number)")).firstMatch
        }
        waits("no calendar") { day(18).exists }
        // Only every seventh day fits.
        day(20).tap()
        day(18).tap()
        app.buttons["Done"].tap()
        waits("the date did not arrive") { acts.last == "answer ask-1 text 2027-01-18" }

        try asks("date", for: "Clear")
        app.buttons["Clear"].tap()
        waits("the field was not cleared") { acts.last == "answer ask-1 text " }

        try asks("today", for: "Done")
        XCTAssertFalse(app.buttons["Clear"].exists, "an empty field can be cleared")
        app.buttons["Done"].tap()
        let (year, month, today) = { ($0.year!, $0.month!, $0.day!) }(Calendar(identifier: .gregorian).dateComponents([.year, .month, .day], from: .now))
        waits("an empty field does not start today") { acts.last == String(format: "answer ask-1 text %04d-%02d-%02d", year, month, today) }

        try asks("week", for: "Done")
        XCTAssert(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Week 53 of 2026'")).firstMatch.exists, "the week has no name")
        app.buttons["Done"].tap()
        waits("the week did not arrive") { acts.last == "answer ask-1 text 2026-W53" }

        try asks("datetime", for: "Done")
        day(20).tap()
        app.buttons["Done"].tap()
        waits("the date and time did not arrive") { acts.last == "answer ask-1 text 2027-01-20T09:30" }
    }

    @MainActor
    func testTheWheelsTurn() throws {
        try asks("time", for: "Done")
        let wheels = app.pickerWheels
        wheels.element(boundBy: 1).adjust(toPickerWheelValue: "15")
        try keep("ask-time-turned")
        app.buttons["Done"].tap()
        waits("the time did not arrive") { acts.last == "answer ask-1 text 13:15" }

        try asks("seconds", for: "Done")
        XCTAssertFalse(app.buttons["Clear"].exists, "a field that must be filled in can be cleared")
        wheels.matching(NSPredicate(format: "value == '30'")).firstMatch.adjust(toPickerWheelValue: "07")
        app.buttons["Done"].tap()
        waits("the seconds did not arrive") { acts.last == "answer ask-1 text 13:45:07" }

        try asks("month", for: "Done")
        wheels.element(boundBy: 0).adjust(toPickerWheelValue: "May")
        app.buttons["Done"].tap()
        waits("the month did not arrive") { acts.last == "answer ask-1 text 2027-05" }
    }

    @MainActor
    func testAColourIsKeptWhenItIsPutAway() throws {
        try asks("color", for: "Done")
        app.buttons["Done"].tap()
        waits("nothing chosen is not No") { acts.last == "answer ask-1 no" }

        for swipes in [false, true] {
            try asks("color", for: "Done")
            app.windows.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.4)).tap()
            sleep(1)
            try keep("ask-color-chosen")
            if swipes {
                let top = app.windows.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.1))
                top.press(forDuration: 0.05, thenDragTo: top.withOffset(CGVector(dx: 0, dy: 600)))
            } else {
                app.buttons["Done"].tap()
            }
            waits("the colour was not kept") { acts.last?.range(of: "^answer ask-1 text #[0-9a-f]{6}$", options: .regularExpression) != nil }
            XCTAssertNotEqual(acts.last, "answer ask-1 text #3a7bd5", "it is the one the page had")
        }
    }

    @MainActor
    func testAFolderAndAPhotoFromTheCamera() throws {
        try asks("folder", for: "Files")
        XCTAssert(app.staticTexts["Choose a folder"].exists, "it does not say that it wants a folder")
        XCTAssertFalse(app.buttons["Photos"].exists || app.buttons["Camera"].exists, "a folder is none of these")
        // The bar behind the sheet has one too.
        try XCTUnwrap(app.buttons.matching(identifier: "Files").allElementsBoundByIndex.first { $0.isHittable }, "no way to the folders").tap()
        sleep(4)
        try keep("ask-folder-files")

        try asks("files", for: "Camera")
        app.buttons["Camera"].tap()
        waits("the photo did not arrive", for: 20) { acts.last == "answer ask-1 files file-1" }
        XCTAssert(acts.contains { $0.range(of: "^file Photo [0-9-]{10} [0-9.]{8}\\.jpg$", options: .regularExpression) != nil }, "no photo went over: \(acts)")
    }

    @MainActor
    func testPhotosGoToThePage() throws {
        launch("taken", ["-Ask", "files"])
        XCTAssert(app.buttons["Photos"].waitForExistence(timeout: 20), "no way to the photos")
        app.buttons["Photos"].tap()
        let photo = app.scrollViews.images.matching(NSPredicate(format: "label BEGINSWITH %@", "Photo")).firstMatch
        XCTAssert(photo.waitForExistence(timeout: 20), "the photos did not open")
        photo.tap()
        app.buttons["Add"].firstMatch.tap()
        waits("the photo did not arrive", for: 20) { acts.last == "answer ask-1 files file-1" }
        XCTAssert(acts.contains { $0.hasPrefix("file ") }, "no file went over: \(acts)")
    }

    @MainActor
    func testAPageTheTerminalServesOpens() throws {
        launch("terminal")
        XCTAssert(app.buttons["Open page"].waitForExistence(timeout: 20), "no way to the page")
        app.buttons["Open page"].tap()
        XCTAssert(app.buttons["Address"].waitForExistence(timeout: 5), "the browser did not open")
        waits("its page did not open") { acts.contains("open http://localhost:5173/") }
    }
}
