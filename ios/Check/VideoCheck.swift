import XCTest

/// The newest video in Photos is picked for a message, shows in the box with its length, and leaves it again.
/// Run by `scripts/mac.py sim --video`, which puts it there.
final class VideoCheck: XCTestCase {
    @MainActor
    func testAVideoJoinsAMessage() throws {
        continueAfterFailure = false
        let shots = URL(filePath: try XCTUnwrap(ProcessInfo.processInfo.environment["SHOTS"], "no folder was passed"))
        let app = XCUIApplication()

        @MainActor func picture(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: shots.appending(path: "video-\(name).png"))
        }
        @MainActor func need(_ element: XCUIElement, _ what: String) throws {
            if element.waitForExistence(timeout: 30) { return }
            try picture("missing")
            XCTFail("\(what) did not show")
        }

        app.launchArguments = ["-Screen", "chat"]
        app.launch()
        let add = app.buttons["Add photos or videos"].firstMatch
        try need(add, "the message box")
        add.tap()
        let newest = app.images["PXGGridLayout-Info"].firstMatch
        try need(newest, "the picker")
        try picture("picker")
        newest.tap()
        let done = app.buttons.matching(NSPredicate(format: "label IN {'Add', 'Done'}")).firstMatch
        try need(done, "the picker's button")
        done.tap()
        // Its length is read from the file, so a video that could not be read shows none.
        let video = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'Video, 0:'")).firstMatch
        try need(video, "the video in the box")
        XCTAssertNotEqual(video.label, "Video, 0:00")
        try picture("picked")
        app.buttons["Remove"].firstMatch.tap()
        XCTAssert(video.waitForNonExistence(timeout: 10), "it stayed in the box")
    }
}
