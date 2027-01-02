import XCTest

/// `ios/App/LiveRules.swift` and `ios/Shared/IconMemory.swift`, without the app.
final class RulesCheck: XCTestCase {
    func testQuietKeepsTheOwnersOrder() {
        var order = QuietOrder()
        XCTAssertEqual(QuietOrder.arranged(["b", "a"], by: order.projects), ["b", "a"], "the newest is not first at first")
        order.put(projects: ["a", "c", "b"])
        XCTAssertEqual(QuietOrder.arranged(["new", "b", "a"], by: order.projects), ["new", "a", "b"])
        // "c" has nothing quiet meanwhile.
        order.put(projects: ["b", "new", "a"])
        XCTAssertEqual(QuietOrder.arranged(["a", "b", "c", "new"], by: order.projects), ["b", "new", "c", "a"])

        order.put(sessions: ["3", "1", "2"], of: "a", all: ["1", "2", "3"])
        order.put(sessions: ["2", "3"], of: "a", all: ["1", "2", "3"])
        XCTAssertEqual(order.sessions["a"], ["2", "1", "3"], "one at work lost its place")
        order.put(sessions: ["3", "2"], of: "a", all: ["2", "3"])
        XCTAssertEqual(order.sessions["a"], ["3", "2"], "a deleted one is kept")
        XCTAssertNil(order.sessions["b"])
    }

    func testAnIconStaysWithoutItsDevice() throws {
        var here: Set<String> = ["a1", "b1"]
        var memory = IconMemory()
        func icon(_ sent: String?, _ project: String, on device: String?) -> String? {
            memory.icon(sent, of: project, on: device) { here.contains($0) }
        }
        XCTAssertNil(icon(nil, "Harbor", on: "pc"))
        XCTAssertEqual(icon("a1", "Harbor", on: "pc"), "a1")
        memory.keep("a1", of: "Harbor", on: "pc")
        memory.keep("b1", of: "Harbor", on: "laptop")
        XCTAssertEqual(icon(nil, "Harbor", on: "pc"), "a1", "a device that names none yet loses its icon")
        XCTAssertEqual(icon(nil, "Harbor", on: "laptop"), "b1", "it takes another device's before its own")
        XCTAssertEqual(icon(nil, "Harbor", on: "mac"), "b1", "one that never had it does not take another's")
        XCTAssertEqual(icon(nil, "Harbor", on: nil), "b1")
        XCTAssertNil(icon(nil, "Lighthouse", on: "pc"), "another project's icon")
        XCTAssertEqual(icon("a2", "Harbor", on: "pc"), "a1", "the old one goes before the new one is here")
        here.insert("a2")
        XCTAssertEqual(icon("a2", "Harbor", on: "pc"), "a2")
        memory.keep("a2", of: "Harbor", on: "pc")
        XCTAssertEqual(memory.all, ["a2", "b1"])

        memory = try JSONDecoder().decode(IconMemory.self, from: JSONEncoder().encode(memory))
        XCTAssertEqual(icon(nil, "Harbor", on: "pc"), "a2", "gone after a restart")
        memory.keep(only: ["laptop"])
        XCTAssertEqual(memory.all, ["b1"], "a device that is no longer paired is remembered")
        memory.keep("b1", of: "", on: "laptop")
        XCTAssertNil(icon(nil, "", on: "laptop"), "sessions without a project have an icon")
    }

    func testWhatASessionWaitsFor() throws {
        let calendar = Calendar.current
        let now = try XCTUnwrap(calendar.date(from: DateComponents(year: 2027, month: 1, day: 4, hour: 9)))
        func until(_ days: Int) throws -> (line: String, at: Date) {
            let day = try XCTUnwrap(calendar.date(byAdding: .day, value: days, to: now))
            let at = try XCTUnwrap(calendar.date(bySettingHour: 14, minute: 30, second: 0, of: day))
            return (WaitedFor.words(what: nil, untilMs: Int64(at.timeIntervalSince1970 * 1000), now: now), at)
        }
        let time = try until(0).at.formatted(date: .omitted, time: .shortened)
        XCTAssertEqual(WaitedFor.words(what: "2 agents", untilMs: nil, now: now), "Waits for 2 agents")
        XCTAssertEqual(try until(0).line, "Waits until \(time)")
        XCTAssertEqual(try until(1).line, "Waits until tomorrow, \(time)")
        XCTAssertEqual(try until(3).line, "Waits until \(try until(3).at.formatted(.dateTime.weekday(.wide))), \(time)")
        XCTAssertEqual(try until(7).line, "Waits until \(try until(7).at.formatted(.dateTime.day().month(.abbreviated))), \(time)")
    }

    func testAHeldRowStaysAmongTheOthers() {
        var rows = LiftedRows(order: ["a", "b", "c"], heights: ["a": 50, "b": 200, "c": 50], held: "a")
        XCTAssertEqual(rows.kept(-80), 0)
        XCTAssertEqual(rows.kept(900), 250, "it goes under the last one")
        rows.move(to: 99)
        XCTAssertEqual(rows.order, ["a", "b", "c"])
        rows.move(to: 101)
        XCTAssertEqual(rows.order, ["b", "a", "c"])
        rows.move(to: 101)
        XCTAssertEqual(rows.order, ["b", "a", "c"], "it goes back and forth under a still finger")
        XCTAssertEqual(rows.slot, 200)
        rows.move(to: rows.kept(900))
        XCTAssertEqual(rows.order, ["b", "c", "a"])
        rows.move(to: 0)
        XCTAssertEqual(rows.order, ["a", "b", "c"])
    }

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

    /// Goes on by `steps`, 20 points at a time, and says what became of the bar.
    private func read(_ reading: Reading, _ at: inout Reading.At, by steps: Int) -> [Bool] {
        (0..<abs(steps)).compactMap { _ in
            at.offset += steps > 0 ? 20 : -20
            at.below -= steps > 0 ? 20 : -20
            return reading.folds(at: at, byHand: true)
        }
    }

    func testTheBarFoldsOnlyWithMuchLeftToRead() {
        let reading = Reading()
        var at = Reading.At(offset: 2_000, below: 3_000, height: 5_600, room: 600)
        _ = reading.folds(at: at, byHand: false)
        XCTAssertEqual(Set(read(reading, &at, by: 10)), [true], "not folded on the way down")
        XCTAssertEqual(Set(read(reading, &at, by: -10)), [false], "not unfolded on the way up")
        _ = read(reading, &at, by: 150)
        XCTAssertEqual(at.below, 0)
        XCTAssertEqual(reading.folds(at: at, byHand: true), false, "not unfolded at the end")
        XCTAssertFalse(read(reading, &at, by: -20).contains(true))
        XCTAssertFalse(read(reading, &at, by: 20).contains(true), "folded although the end is near")
    }

    func testTheBarStaysWhileAReplyGrows() {
        let reading = Reading()
        var at = Reading.At(offset: 5_000, below: 0, height: 5_600, room: 600)
        for _ in 0..<50 {
            at.height += 90
            at.below += 90
            XCTAssertNotEqual(reading.folds(at: at, byHand: true), true)
            // The page follows to its end, under a finger too.
            at.offset += 90
            at.below = 0
            XCTAssertNotEqual(reading.folds(at: at, byHand: true), true)
        }
    }

    func testTheBarStaysWhenOlderRowsComeInAbove() {
        let reading = Reading()
        var at = Reading.At(offset: 900, below: 5_000, height: 6_500, room: 600)
        _ = reading.folds(at: at, byHand: false)
        XCTAssertEqual(Set(read(reading, &at, by: -10)), [false])
        at.height += 3_000
        at.below += 3_000
        XCTAssertNotEqual(reading.folds(at: at, byHand: true), true)
        at.offset += 3_000
        at.below -= 3_000
        XCTAssertNotEqual(reading.folds(at: at, byHand: true), true, "the page's own jump folded it")
        XCTAssertFalse(read(reading, &at, by: -10).contains(true))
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

    func testAPagesMomentsAreReadAndWritten() {
        for (kind, texts) in [
            (.date, ["1970-01-01", "2027-01-01", "2024-02-29", "2000-02-29", "1969-12-31", "0001-01-01", "1582-10-10"]),
            (.time, ["00:00", "13:45", "13:45:30", "23:59:59.500"]),
            (.dateTime, ["2027-01-01T13:45", "1969-12-31T23:59:30"]),
            (.month, ["1970-01", "2027-01", "1969-12"]),
            (.week, ["1970-W01", "2020-W53", "2026-W53", "2027-W01", "1969-W52"]),
        ] as [(Moment.Kind, [String])] {
            let field = Moment(kind)
            for text in texts { XCTAssertEqual(field.read(text).map(field.write), text) }
        }
        XCTAssertEqual(["2023-02-29", "1900-02-29", "2027-13-01", "2027-1", "tomorrow", "", "+2027-01-01"].map(Moment(.date).read), Array(repeating: nil, count: 7))
        XCTAssertEqual(["24:00", "9", "13:60", "13:45.5", "１３:45"].map(Moment(.time).read), Array(repeating: nil, count: 5))
        XCTAssertEqual(["2027-W53", "2027-W00", "2027-05"].map(Moment(.week).read), Array(repeating: nil, count: 3))
        XCTAssertEqual(Moment(.dateTime).read("2027-01-01 13:45"), Moment(.dateTime).read("2027-01-01T13:45"))
    }

    func testAPagesMomentStartsAtItsValueOrNow() throws {
        // Half past midnight on 2027-01-01 in Kuala Lumpur, and still the day before at GMT.
        let now = try XCTUnwrap(ISO8601DateFormatter().date(from: "2026-12-31T16:30:40Z"))
        let zone = try XCTUnwrap(TimeZone(identifier: "Asia/Kuala_Lumpur"))
        func start(_ field: Moment, _ value: String = "") -> String { field.write(field.start(value, now: now, zone: zone)) }
        XCTAssertEqual(start(Moment(.date)), "2027-01-01")
        XCTAssertEqual(start(Moment(.week)), "2026-W53")
        XCTAssertEqual(start(Moment(.month)), "2027-01")
        XCTAssertEqual(start(Moment(.time)), "00:30")
        XCTAssertEqual(start(Moment(.dateTime)), "2027-01-01T00:30")
        XCTAssertEqual(start(Moment(.date), "2024-02-29"), "2024-02-29")
        XCTAssertEqual(start(Moment(.date), "soon"), "2027-01-01")
        XCTAssertEqual(start(Moment(.date, min: "2027-03-01"), ""), "2027-03-01")
        XCTAssertEqual(start(Moment(.date, max: "2026-06-30"), "2027-05-05"), "2026-06-30")
        XCTAssertEqual(start(Moment(.time, step: 900)), "00:30")
        XCTAssertEqual(start(Moment(.time, step: 900), "10:08"), "10:15")
    }

    func testAPagesMomentKeepsToItsSteps() throws {
        func fit(_ field: Moment, _ text: String) throws -> String { field.write(field.fit(try XCTUnwrap(field.read(text)))) }
        let weekly = Moment(.date, min: "2027-01-04", max: "2027-01-28", step: 7, from: "2027-01-04")
        XCTAssertEqual(try (1...31).filter { weekly.allows(try XCTUnwrap(weekly.read(String(format: "2027-01-%02d", $0)))) }, [4, 11, 18, 25])
        XCTAssertEqual(try fit(weekly, "2027-01-13"), "2027-01-11")
        XCTAssertEqual(try fit(weekly, "2027-02-20"), "2027-01-25", "the next step is after the end")
        XCTAssertEqual(try fit(weekly, "2020-01-01"), "2027-01-04")
        // Steps that start before 1970 too.
        XCTAssertEqual(try fit(Moment(.date, step: 7, from: "2027-01-04"), "1969-12-30"), "1969-12-29")

        let night = Moment(.time, min: "22:00", max: "06:00", step: 900, from: "22:00")
        for (text, wanted) in [("23:50", "23:45"), ("03:00", "03:00"), ("07:00", "06:00"), ("20:00", "22:00"), ("23:59", "23:45")] {
            XCTAssertEqual(try fit(night, text), wanted)
        }
        XCTAssertNil(night.limits)
        XCTAssertEqual(try fit(Moment(.date, min: "2027-02-01", max: "2027-01-01"), "2027-01-15"), "2027-02-01")

        XCTAssertEqual(Moment(.time, step: 900).minutes, 15)
        XCTAssertEqual(Moment(.time, step: 900, from: "10:05").minutes, 5, "the steps do not begin at the hour")
        XCTAssertEqual(Moment(.time, step: 60).minutes, 1)
        XCTAssertEqual(Moment(.time, step: 3_600).minutes, 30)
        XCTAssertEqual(Moment(.time, step: 60).seconds(at: 0), [])
        XCTAssertEqual(Moment(.time, step: 15).seconds(at: 0), [0, 15, 30, 45])
        XCTAssertEqual(Moment(.time, step: 0.5).seconds(at: 0).count, 60)
        XCTAssertEqual(Moment(.time).seconds(at: 0), [])
        XCTAssertEqual(Moment(.time).seconds(at: 30_000).count, 60)
    }
}
