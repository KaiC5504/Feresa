import XCTest

/// A picture that came from the PC goes into Photos, opens, and is then sent back by the picker and by the share
/// button of Photos, each time as the file it was. Run by `scripts/mac.py sim --files`.
final class FilesCheck: XCTestCase {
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
        let open = app.buttons["Open"].firstMatch
        try need(open, "the picture that came", in: app)
        sleep(2)
        XCTAssertFalse(app.buttons["OK"].exists, "Photos did not take the picture")
        open.tap()
        sleep(2)
        try picture("opened")

        app.launchArguments = ["-Screen", "nofiles"]
        app.launch()
        app.buttons["Send photos"].firstMatch.tap()
        // The newest is the first.
        let newest = app.images["PXGGridLayout-Info"].firstMatch
        try need(newest, "the picker", in: app)
        newest.tap()
        let add = app.buttons.matching(NSPredicate(format: "label IN {'Add', 'Done'}")).firstMatch
        try need(add, "the picker's button", in: app)
        add.tap()
        let sent = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'In Downloads on your PC'"))
        try need(sent.firstMatch, "what was picked", in: app)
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
        let taken = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'In Downloads on your PC'"))
        try need(taken.firstMatch, "what was shared", in: app)
        print("FILES shared: \(taken.firstMatch.label)")
        try picture("taken")
    }
}
