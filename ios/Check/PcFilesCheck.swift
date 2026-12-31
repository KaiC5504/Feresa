import XCTest

/// The app against a real PC, by taps: a picture comes from it, and is sent back into a folder there.
/// Run by `scripts/mac.py sim --pc-files`, beside the test on the PC that gives the code and the folder.
final class PcFilesCheck: XCTestCase {
    @MainActor
    func testAPictureComesFromThePcAndGoesBack() throws {
        continueAfterFailure = false
        let given = ProcessInfo.processInfo.environment
        let code = try XCTUnwrap(given["PAIR_CODE"], "no code was passed")
        let folder = try XCTUnwrap(given["PC_FOLDER"], "no folder on the PC was passed")
        let shots = URL(filePath: try XCTUnwrap(given["SHOTS"], "no folder for the pictures was passed"))
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")

        let app = XCUIApplication()
        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "pcfiles-\(name).png"))
        }
        /// Answers what iOS asks meanwhile, about notifications, the network and Photos.
        @MainActor func need(_ element: XCUIElement, _ what: String, seconds: Int = 40) throws {
            let allow = system.alerts.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Allow'")).firstMatch
            for _ in 0..<seconds {
                if allow.exists { allow.tap() }
                if element.waitForExistence(timeout: 1) { return }
            }
            try picture("missing")
            XCTFail("\(what) did not show")
        }

        app.launchArguments = ["-PairCode", code, "-filesFolder", folder]
        app.launch()
        let files = app.buttons["Files"].firstMatch
        try need(files, "Home")
        // What iOS asks can come up just then and take the tap.
        for _ in 0..<5 where !app.buttons["Send"].exists {
            files.tap()
            try need(app.buttons.firstMatch, "the app")
            _ = app.buttons["Send"].waitForExistence(timeout: 5)
        }
        try need(app.buttons.matching(NSPredicate(format: "label CONTAINS 'From '")).firstMatch, "the picture from the PC", seconds: 60)
        // Photos is asked, and takes it, just after.
        try need(app.buttons["Send"].firstMatch, "the page")
        sleep(3)
        if system.alerts.firstMatch.exists { try need(app.buttons["Send"].firstMatch, "the page") }
        XCTAssertFalse(app.buttons["OK"].exists, "Photos did not take the picture")
        try picture("came")

        app.buttons["Send"].firstMatch.tap()
        try need(app.buttons["Another folder"].firstMatch, "the Send sheet")
        app.buttons["Another folder"].firstMatch.tap()
        try need(app.staticTexts["inside"].firstMatch, "the PC's folders")
        try picture("folders")
        app.buttons["Use this folder"].firstMatch.tap()

        app.buttons["Send photos"].firstMatch.tap()
        let newest = app.images["PXGGridLayout-Info"].firstMatch
        try need(newest, "the picker")
        newest.tap()
        let add = app.buttons.matching(NSPredicate(format: "label IN {'Add', 'Done'}")).firstMatch
        try need(add, "the picker's button")
        add.tap()
        let sent = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'on your PC'")).firstMatch
        try need(sent, "what was sent", seconds: 60)
        try picture("sent")
        print("FILES sent: \(sent.label)")
    }
}
