import XCTest

/// Run by `scripts/mac.py sim --files`.
final class FilesCheck: XCTestCase {
    @MainActor
    func testFavouritesStayAndTheListIsFoundAndCleared() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "files"]
        app.launch()
        @MainActor func text(_ part: String) -> XCUIElement {
            app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", part)).firstMatch
        }
        XCTAssert(text("Receipt March.pdf").waitForExistence(timeout: 20), "the list did not show")
        XCTAssertFalse(text("Budget 2027.xlsx").exists, "old files are not folded away")
        let find = app.textFields.firstMatch
        find.tap()
        find.typeText("budget")
        XCTAssert(text("Budget 2027.xlsx").waitForExistence(timeout: 5), "the search did not find an old file")
        XCTAssertFalse(text("Receipt March.pdf").exists, "the search left another file")
        app.buttons["Clear the search"].tap()
        find.typeText("img_4023")
        XCTAssert(text("IMG_4021.HEIC and 3 more").waitForExistence(timeout: 5), "the search looks at the first of several only")
        XCTAssertFalse(text("Notes.pdf").exists, "the search left another file")
        app.buttons["Clear the search"].tap()
        find.typeText("\n")
        XCTAssert(text("Receipt March.pdf").waitForExistence(timeout: 5), "the list did not come back")

        app.buttons["Send"].firstMatch.tap()
        app.buttons["Another folder"].firstMatch.tap()
        let star = app.buttons["Favourite Old phone"].firstMatch
        XCTAssert(star.waitForExistence(timeout: 5), "no star on a folder")
        XCTAssertFalse(star.isSelected)
        star.tap()
        XCTAssert(star.isSelected, "the star did not stay on")

        app.terminate()
        app.launchArguments = ["-Screen", "send"]
        app.launch()
        let chip = app.buttons["Old phone"].firstMatch
        XCTAssert(chip.waitForExistence(timeout: 20), "the favourite is gone after a restart")
        chip.tap()
        XCTAssert(chip.isSelected, "a tap did not pick the favourite")
        XCTAssert(app.buttons["Send photos"].firstMatch.isEnabled)
        app.buttons["Travel laptop"].firstMatch.tap()
        sleep(1)
        XCTAssertFalse(chip.exists, "one device shows the favourites of another")
        app.buttons["Studio"].firstMatch.tap()

        let missing = app.buttons["Old builds"].firstMatch
        XCTAssert(missing.waitForExistence(timeout: 5))
        XCTAssertEqual(missing.value as? String, "Can't be found")
        missing.tap()
        XCTAssert(text("Old builds can't be found on Studio.").waitForExistence(timeout: 5), "it does not say that the folder is gone")
        XCTAssertFalse(app.buttons["Send photos"].firstMatch.isEnabled, "files can be sent to a folder that is gone")
        app.buttons["Remove Old builds"].firstMatch.tap()
        sleep(1)
        XCTAssertFalse(missing.exists, "the favourite stayed")
        XCTAssert(app.buttons["Downloads"].firstMatch.isSelected)

        app.terminate()
        app.launchArguments = ["-Screen", "files"]
        app.launch()
        let clear = app.buttons["Clear finished"].firstMatch
        XCTAssert(clear.waitForExistence(timeout: 20))
        for _ in 0..<6 where clear.frame.maxY > app.buttons["Send"].firstMatch.frame.minY { app.swipeUp() }
        clear.tap()
        app.buttons["Clear"].firstMatch.tap()
        sleep(1)
        XCTAssertFalse(text("Receipt March.pdf").exists, "a finished one stayed")
        XCTAssert(text("server.key").exists, "the failed one went too")
        XCTAssert(text("Notes.pdf").exists, "a waiting one went too")
    }

    /// A picture that came from the PC goes into Photos, opens, and is then sent back by the picker and by the share
    /// button of Photos, each time as the file it was.
    @MainActor
    func testAPictureGoesThroughPhotosAndBack() throws {
        continueAfterFailure = false
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")

        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "files-\(name).png"))
        }
        /// Fails with a picture and the names of what is on screen.
        @MainActor func need(_ element: XCUIElement, _ what: String, in app: XCUIApplication) throws {
            if element.waitForExistence(timeout: 20) { return }
            try picture("missing")
            try app.debugDescription.write(to: shots.appending(path: "files-missing.txt"), atomically: true, encoding: .utf8)
            XCTFail("\(what) did not show")
        }

        let app = XCUIApplication()
        app.launchArguments = ["-Screen", "landed"]
        app.launch()
        let allow = system.alerts.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Allow'")).firstMatch
        try need(allow, "the question about Photos", in: app)
        try picture("asked")
        allow.tap()
        let open = app.buttons.matching(NSPredicate(format: "label CONTAINS 'From '")).firstMatch
        try need(open, "the picture that came", in: app)
        sleep(2)
        XCTAssertFalse(app.buttons["OK"].exists, "Photos did not take the picture")
        open.tap()
        sleep(2)
        try picture("opened")

        app.launchArguments = ["-Screen", "nofiles"]
        app.launch()
        app.buttons["Send"].firstMatch.tap()
        let photos = app.buttons["Send photos"].firstMatch
        try need(photos, "the Send sheet", in: app)
        try picture("send")
        photos.tap()
        // The newest is the first.
        let newest = app.images["PXGGridLayout-Info"].firstMatch
        try need(newest, "the picker", in: app)
        newest.tap()
        let add = app.buttons.matching(NSPredicate(format: "label IN {'Add', 'Done'}")).firstMatch
        try need(add, "the picker's button", in: app)
        add.tap()
        let sent = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'In Downloads on '"))
        try need(sent.firstMatch, "what was picked", in: app)
        sleep(1)
        XCTAssertFalse(photos.exists, "the Send sheet stayed")
        XCTAssert(sent.firstMatch.label.contains("Lighthouse.png"), "it lost its name: \(sent.firstMatch.label)")
        try picture("picked")

        let gallery = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
        gallery.launch()
        let go = gallery.buttons["Continue"].firstMatch
        if go.waitForExistence(timeout: 6) { go.tap() }
        let share = gallery.buttons["Share"].firstMatch
        // Photos opens where it was left, which may be one photo.
        if !share.waitForExistence(timeout: 6) {
            let all = gallery.images.matching(identifier: "PXGGridLayout-Info")
            try need(all.firstMatch, "the photos in Photos", in: gallery)
            all.element(boundBy: all.count - 1).tap()
        }
        try need(share, "the share button", in: gallery)
        share.tap()
        let feresa = gallery.descendants(matching: .any).matching(NSPredicate(format: "label == 'Feresa'")).firstMatch
        try need(feresa, "Feresa among the apps to share to", in: gallery)
        try picture("sharing")
        feresa.tap()
        let ready = gallery.staticTexts["1 photo ready"].firstMatch
        try need(ready, "the share sheet", in: gallery)
        try picture("shared")
        gallery.buttons["Done"].firstMatch.tap()
        sleep(1)

        app.launchArguments = ["-Screen", "nofiles"]
        app.launch()
        let taken = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'In Downloads on '"))
        try need(taken.firstMatch, "what was shared", in: app)
        print("FILES shared: \(taken.firstMatch.label)")
        try picture("taken")
    }
}
