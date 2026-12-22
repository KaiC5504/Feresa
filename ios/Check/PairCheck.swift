import XCTest

/// The app against a real PC, by taps: pairs, allows the first command that waits and follows its chat.
/// Run by `scripts/mac.py sim --pair`, which passes the code and the folder for the pictures.
final class PairCheck: XCTestCase {
    @MainActor
    func testPairAllowAndFollow() throws {
        continueAfterFailure = false
        let given = ProcessInfo.processInfo.environment
        let code = try XCTUnwrap(given["PAIR_CODE"], "no code was passed")
        let shots = try XCTUnwrap(given["SHOTS"], "no folder was passed")
        func shot(_ name: String) throws {
            // A transition may still be running.
            sleep(1)
            let file = URL(filePath: shots).appending(path: "pair-\(name).png")
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
        }

        let app = XCUIApplication()
        app.launchArguments = ["-PairCode", code]
        app.launch()
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if system.waitForExistence(timeout: 40) {
            try shot("asked")
            system.tap()
        }

        let allow = app.buttons["Allow once"].firstMatch
        if !allow.waitForExistence(timeout: 40) {
            try shot("nothing-waits")
            XCTFail("nothing waits on Home")
        }
        try shot("home")
        allow.tap()
        XCTAssert(allow.waitForNonExistence(timeout: 20), "the answer did not come back")
        try shot("allowed")

        app.buttons.containing(NSPredicate(format: "label CONTAINS 'Count for the phone'")).firstMatch.tap()
        XCTAssert(app.staticTexts["Allowed once"].firstMatch.waitForExistence(timeout: 20), "the chat does not show it")
        sleep(3)
        try shot("chat")
    }
}
