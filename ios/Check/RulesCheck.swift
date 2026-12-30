import XCTest

/// `ios/App/LiveRules.swift`, without the app.
final class RulesCheck: XCTestCase {
    func testCtrl() {
        XCTAssertEqual(["c", "C", "[", " ", "?", "1", "é", "ab"].map(Keys.withCtrl), ["\u{3}", "\u{3}", "\u{1b}", "\u{0}", "\u{7f}", "1", "é", "ab"])
        XCTAssertEqual(Keys.arrow(.up), "\u{1b}[A")
        XCTAssertEqual(Keys.arrow(.left, ctrl: true), "\u{1b}[1;5D")
    }

    @MainActor
    func testNothingFollowsWhatFailed() async {
        var sent: [String] = []
        let line = OneByOne<String> { _, _ in nil } send: { text in
            await Task.yield()
            sent.append(text)
            return text != "bad"
        }
        for text in ["one", "bad", "then", "\r"] { line.add(text) }
        for _ in 0..<200 where sent.count < 2 { await Task.yield() }
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(sent, ["one", "bad"])
        line.add("again")
        for _ in 0..<200 where sent.count < 3 { await Task.yield() }
        XCTAssertEqual(sent.last, "again")
    }

    func testThePictureGoesAheadUntilThePageDoes() {
        var drag = PageDrag()
        drag.move(-30, height: 700)
        drag.move(-20, height: 700)
        XCTAssertEqual(drag.ahead, -50)
        drag.heard(-30)
        drag.picture()
        XCTAssertEqual(drag.ahead, -20, "what the PC has yet to hear is not in its picture")
        drag.heard(-20)
        XCTAssert(drag.isHeard)
        drag.picture()
        XCTAssertEqual(drag.ahead, 0)

        // At the page's end no picture comes, and the next pull shows nothing that would only go back.
        drag.move(-40, height: 700)
        drag.heard(-40)
        drag.settle()
        drag.move(-40, height: 700)
        XCTAssertEqual(drag.ahead, 0)
        drag.move(15, height: 700)
        XCTAssertEqual(drag.ahead, 15)
    }

    func testPastes() {
        XCTAssertEqual(Keys.parts("one\ntwo\r\nthree"), ["one\rtwo\rthree"])
        XCTAssertEqual(Keys.parts("aa\u{e9}\u{e9}b", most: 4), ["aa\u{e9}", "\u{e9}b"])
        XCTAssertEqual(Keys.parts(""), [])
    }

    func testEdits() {
        func edit(_ old: String, _ new: String) -> [String] {
            let edit = TextEdit(from: old, to: new)
            return ["\(edit.deleted)", edit.typed]
        }
        XCTAssertEqual(edit("", "a"), ["0", "a"])
        XCTAssertEqual(edit("teh", "the "), ["2", "he "])
        XCTAssertEqual(edit("abc", "ab"), ["1", ""])
        XCTAssertEqual(edit("👨‍👩‍👧", ""), ["1", ""])
    }

    func testAddresses() {
        let read = [
            "localhost:5173": "http://localhost:5173", "example.com/a b": nil, "example.com/a?q=1": "https://example.com/a?q=1",
            "192.168.1.4": "http://192.168.1.4", "https://a.b": "https://a.b", " nas:8080/x ": "http://nas:8080/x",
            "wool lamp": nil, "3.14": nil, "me@example.com": nil, "what is c++?": nil, "http://": "http://",
        ] as [String: String?]
        for (typed, address) in read {
            if let address {
                XCTAssertEqual(Address.read(typed), address, typed)
            } else {
                XCTAssert(Address.read(typed)?.hasPrefix("https://www.google.com/search?q=") == true, typed)
            }
        }
        XCTAssertEqual(Address.read("c++"), "https://www.google.com/search?q=c%2B%2B")
        XCTAssertNil(Address.read("  "))
        XCTAssertEqual(Address.short("https://www.example.com/a/b"), "example.com")
        XCTAssertEqual(Address.short("http://localhost:5173/uploads"), "localhost:5173")
        XCTAssert(Address.same("http://localhost:5173", "http://localhost:5173/#top"))
        XCTAssertFalse(Address.same("http://localhost:5173/a", "http://localhost:5173/"))
    }

    func testOutput() {
        XCTAssertEqual(Output.fold([10, 10, 10], cols: 40, most: 9), 0)
        XCTAssertEqual(Output.fold(Array(repeating: 10, count: 100), cols: 40, most: 9), 91)
        XCTAssertEqual(Output.fold([10, 100, 10], cols: 40, most: 3), 2)
        XCTAssertEqual(Output.fold([4_000], cols: 40, most: 9), 0)
        XCTAssertEqual([300, 41_000, 252_000, 7_500_000, -5].map(Output.time), ["0.3s", "41s", "4m 12s", "2h 5m", "0.0s"])
        XCTAssertEqual(Output.again(["a", "b", "a", "", "c\nd"]), ["a", "b"])
        XCTAssert(Output.asksForSecret("[sudo] password for demo: "))
        XCTAssertFalse(Output.asksForSecret("The password is wrong."))
        XCTAssertFalse(Output.asksForSecret("Opinion:"))
        XCTAssertEqual("a字🙂é".map(Output.width), [1, 2, 2, 1])
    }

    @MainActor
    func testTypingGoesInOrderAndTogether() async {
        var sent: [String] = []
        let done = expectation(description: "all of it was sent")
        let line = OneByOne<String> { $0 == "|" || $1 == "|" ? nil : $0 + $1 } send: { text in
            try? await Task.sleep(for: .milliseconds(20))
            sent.append(text)
            if text.hasSuffix("z") { done.fulfill() }
            return true
        }
        for letter in "abc|dz" { line.add(String(letter)) }
        await fulfillment(of: [done], timeout: 5)
        XCTAssertEqual(sent, ["abc", "|", "dz"])
    }
}
