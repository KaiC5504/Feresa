#if DEBUG
import FeresaLink
import SwiftUI
import UIKit

/// Stands in for the PC's terminals and pages on made-up data: it does what is typed and touched, and
/// `live-acts` tells the UI checks what arrived.
final class DemoLive {
    static let shared = DemoLive()

    private var size = CGSize(width: 402, height: 700)
    private var scale: CGFloat = 3
    private var scrolled: CGFloat = 0
    private var typed = ""
    private var field: PageField?
    private var made = 0
    private var looks = 0
    private var covered = false
    private var asked = false
    private var acts: [String] = []
    /// The terminals that do not show.
    private var hidden: [String: TerminalPage] = [:]
    private weak var told: UILabel?
    /// `-Terminals none`, `-Pages none|closed`, `-Lines 500`.
    private let settings = UserDefaults.standard

    // MARK: Terminals

    func look(at place: Look?, _ model: Model) {
        looks += 1
        let mine = looks
        // The PC's answer never comes while the page that asks is still being drawn.
        Task {
            try? await Task.sleep(for: .milliseconds(60))
            if mine == looks { answer(place, model) }
        }
    }

    private func answer(_ place: Look?, _ model: Model) {
        guard let demo = model.demo, let place else {
            (model.terminals, model.pages, model.pagePicture) = (nil, nil, nil)
            return
        }
        switch place {
        case .terminal(_, let terminal):
            if model.terminals == nil {
                var view = demo.terminals
                if settings.string(forKey: "Terminals") == "none" { (view.tabs, view.shown) = ([], nil) }
                let lines = settings.integer(forKey: "Lines")
                if lines > 0, var page = view.shown {
                    page.commands[1].lines = (1...lines).map { line("\($0)  Compiling part \($0) of the uploads, with a name long enough to wrap") }
                    view.shown = page
                }
                model.terminals = view
            }
            if let terminal, terminal != model.terminals?.shown?.terminalId {
                if let old = model.terminals?.shown { hidden[old.terminalId] = old }
                model.terminals?.shown = hidden[terminal] ?? TerminalPage(
                    terminalId: terminal, folder: "D:\\Work\\lighthouse", commands: [], screen: nil)
            }
        case .page(_, let page, let width, let height, let scale):
            size = CGSize(width: CGFloat(width), height: CGFloat(height))
            self.scale = CGFloat(scale)
            tell("look \(width)x\(height)@\(Int(scale))")
            if model.pages == nil {
                var view = demo.pages
                if settings.string(forKey: "Pages") == "none" {
                    view.pages?.tabs = []
                    view.pages?.shown = nil
                }
                if settings.string(forKey: "Pages") == "closed" { view.pages = WebPages(window: false, tabs: [], shown: nil) }
                model.pages = view
            }
            if let page { model.pages?.pages?.shown = page }
            askSomething(model)
            draw(model)
            // `-Cover 1` has another page come over the browser, as one that answers a question does.
            if settings.bool(forKey: "Cover"), !covered {
                covered = true
                Task {
                    try? await Task.sleep(for: .seconds(1))
                    model.path.append(.newSession)
                }
            }
        }
    }

    func startTerminal(_ model: Model) -> String {
        made += 1
        let id = "demo-new-\(made)"
        let title = "Terminal \((model.terminals?.tabs?.count ?? 0) + 1)"
        model.terminals?.tabs?.append(TerminalTab(id: id, title: title, host: nil, ended: false))
        return id
    }

    func endTerminal(_ terminal: String, _ model: Model) -> String? {
        model.terminals?.tabs?.removeAll { $0.id == terminal }
        if model.terminals?.shown?.terminalId == terminal { model.terminals?.shown = nil }
        return nil
    }

    func type(_ data: String, _ model: Model) -> String? {
        if data.contains("unplugged") { return "Studio can't be reached right now." }
        tell("keys " + data.unicodeScalars.map { $0.value < 32 || $0.value == 127 ? "<\($0.value)>" : String($0) }.joined())
        guard var page = model.terminals?.shown, page.screen == nil else { return nil }
        let now = Int64(Date.now.timeIntervalSince1970 * 1000)
        if let last = page.commands.indices.last, page.commands[last].endedMs == nil {
            if data.contains(Keys.interrupt) {
                (page.commands[last].endedMs, page.commands[last].exitCode) = (now, 130)
            } else {
                page.commands[last].lines.append(line(data.replacingOccurrences(of: "\r", with: "")))
            }
        } else {
            page.commands.append(FeresaLink.Command(
                number: (page.commands.last?.number ?? 0) + 1, text: data.replacingOccurrences(of: "\r", with: ""),
                startedMs: now, endedMs: now + 120, exitCode: 0, cut: 0, lines: [line("ok")], page: nil))
        }
        model.terminals?.shown = page
        return nil
    }

    private func line(_ text: String) -> TermLine {
        TermLine(runs: [TermRun(text: text, color: nil, behind: nil, bold: false, dim: false, italic: false, underline: false)])
    }

    // MARK: Pages

    func openPage(_ url: String, _ model: Model) -> String {
        made += 1
        let id = "demo-new-\(made)"
        tell("open \(url)")
        model.pages?.pages?.tabs.append(PageTab(
            id: id, title: "New page", url: url, loading: false, canBack: false, canForward: false, claude: nil, taken: false,
            pointer: nil, field: nil, ask: nil, trouble: nil))
        return id
    }

    func use(_ page: String, _ act: PageAct, _ model: Model) async -> String? {
        try? await Task.sleep(for: .milliseconds(40))
        guard let at = model.pages?.pages?.tabs.firstIndex(where: { $0.id == page }), var tab = model.pages?.pages?.tabs[at] else { return nil }
        switch act {
        case .tap(let x, let y):
            tell("tap \(Int(x)),\(Int(y))")
            field = searchBox.contains(CGPoint(x: CGFloat(x), y: CGFloat(y) + scrolled)) ? .search : nil
        case .scroll(_, _, _, let dy):
            tell("scroll")
            scrolled = min(max(scrolled - CGFloat(dy), 0), 700)
        case .type(let text):
            tell("type \(text)")
            typed += text
        case .press(let key):
            tell("press \(key)")
            if key == .backspace { typed = String(typed.dropLast()) } else if key == .enter { field = nil }
        case .go(let url):
            tell("go \(url)")
            tab.url = url
        case .back:
            tell("back")
            (tab.canBack, tab.canForward) = (false, true)
        case .forward:
            tell("forward")
            (tab.canBack, tab.canForward) = (true, false)
        case .reload: tell("reload")
        case .close:
            model.pages?.pages?.tabs.remove(at: at)
            model.pages?.pages?.shown = model.pages?.pages?.tabs.first?.id
            return nil
        case .takeOver: tab.taken = true
        case .giveBack: (tab.taken, field) = (false, nil)
        case .answer(let ask, let reply):
            tell("answer \(ask) \(Self.words(reply))")
            tab.ask = nil
            // As a list whose page asks whether it is meant.
            if settings.string(forKey: "Ask") == "sure", ask == "ask-1" {
                tab.ask = PageAsk(id: "ask-2", what: .words(title: "lighthouse.test says", text: "Are you sure?", yes: "OK", no: "Cancel", value: nil))
            }
        }
        tab.field = field
        model.pages?.pages?.tabs[at] = tab
        draw(model)
        return nil
    }

    /// `-Ask alert|confirm|prompt|signin|list|sure|long|several|manyseveral|date|today|time|seconds|datetime|month|week|color|folder|files`
    /// has the page ask that, once.
    private func askSomething(_ model: Model) {
        guard let kind = settings.string(forKey: "Ask"), !asked,
              let at = model.pages?.pages?.tabs.firstIndex(where: { $0.id == model.pages?.pages?.shown }) else { return }
        asked = true
        func option(_ text: String, _ group: String? = nil, chosen: Bool = false, disabled: Bool = false) -> PageOption {
            PageOption(text: text, group: group, chosen: chosen, disabled: disabled)
        }
        func moment(
            _ title: String, _ of: PageMoment, _ value: String, min: String? = nil, max: String? = nil, step: Double, from: String? = nil,
            required: Bool = false
        ) -> PageAskKind {
            .moment(title: title, of: of, value: value, min: min, max: max, step: step, from: from, required: required)
        }
        let site = "lighthouse.test says"
        let what: PageAskKind = switch kind {
        case "alert": .words(title: site, text: "The upload is done.", yes: "OK", no: nil, value: nil)
        case "confirm": .words(title: site, text: "Remove this upload? You cannot undo this.", yes: "OK", no: "Cancel", value: nil)
        case "prompt": .words(title: site, text: "A name for this upload", yes: "OK", no: "Cancel", value: "Harbor")
        case "signin": .signIn(title: "Sign in to lighthouse.test", text: "It says: Staff only")
        case "list", "sure": .list(title: "Try again after", options: [
            option("1 minute"), option("5 minutes", chosen: true), option("1 hour"), option("Never", disabled: true),
        ], several: false)
        case "several": .list(title: "Tell me about", options: [
            option("Finished uploads", chosen: true), option("Failed uploads"), option("New files"), option("Comments", disabled: true),
        ], several: true)
        case "long": .list(title: "Country", options: Locale.Region.isoRegions.prefix(80).enumerated().map {
            option("\($1.identifier) \($0 + 1)", $0 < 40 ? "First" : "Then", chosen: $0 == 50)
        }, several: false)
        case "manyseveral": .list(title: "Countries", options: (1...40).map { option("Country \($0)", chosen: $0 == 2) }, several: true)
        case "date": moment("Arrives on", .date, "2027-01-04", min: "2027-01-04", max: "2027-06-30", step: 7, from: "2027-01-04")
        case "today": moment("Starts on", .date, "", step: 1)
        case "time": moment("Every day at", .time, "13:45", step: 900)
        case "seconds": moment("Starts at", .time, "13:45:30", step: 1, required: true)
        case "datetime": moment("Runs at", .dateTime, "2027-01-15T09:30", step: 60)
        case "month": moment("Paid until", .month, "2027-03", step: 1)
        case "week": moment("Sprint", .week, "2026-W53", step: 1)
        case "color": .color(title: "Label colour", value: "#3a7bd5")
        case "folder": .files(several: true, accepts: [], folder: true)
        default: .files(several: true, accepts: ["image/*", ".pdf"], folder: false)
        }
        model.pages?.pages?.tabs[at].ask = PageAsk(id: "ask-1", what: what)
    }

    private static func words(_ reply: PageReply) -> String {
        switch reply {
        case .no: "no"
        case .yes: "yes"
        case .text(let text): "text \(text)"
        case .signIn(let user, let password): "sign in \(user) \(password)"
        case .pick(let at): "pick \(at)"
        case .picks(let at): "picks \(at.map(String.init).joined(separator: " "))"
        case .files(let files): "files \(files.joined(separator: " "))"
        }
    }

    func givePageFile(_ name: String) -> String {
        made += 1
        tell("file \(name)")
        return "file-\(made)"
    }

    /// What the camera would take, as the simulator has none.
    static var photo: UIImage {
        UIGraphicsImageRenderer(size: CGSize(width: 120, height: 90)).image { canvas in
            UIColor.orange.setFill()
            canvas.fill(CGRect(x: 0, y: 0, width: 120, height: 90))
        }
    }

    private let searchBox = CGRect(x: 24, y: 172, width: 330, height: 48)

    private func draw(_ model: Model) {
        guard let page = model.pages?.pages?.shown else { return }
        let format = UIGraphicsImageRendererFormat()
        format.scale = scale
        let picture = UIGraphicsImageRenderer(size: size, format: format).image { canvas in
            UIColor(red: 0.96, green: 0.945, blue: 0.91, alpha: 1).setFill()
            canvas.fill(CGRect(origin: .zero, size: size))
            canvas.cgContext.translateBy(x: 0, y: -scrolled)
            sheet(docs: page != "demo-page")
            let tab = model.pages?.pages?.tabs.first { $0.id == page }
            if let tab, tab.claude != nil, !tab.taken, let at = tab.pointer {
                let arrow = Path(outline: IconName.pick.outline).applying(.init(translationX: CGFloat(at.x) - 5, y: CGFloat(at.y) - 5))
                UIColor(Color.claude).setFill()
                UIBezierPath(cgPath: arrow.cgPath).fill()
            }
        }
        guard let data = picture.jpegData(compressionQuality: 0.85) else { return }
        model.pagePicture = PagePicture(pageId: page, width: Float(size.width), height: Float(size.height), data: data)
    }

    private func sheet(docs: Bool) {
        let ink = UIColor(white: 0.12, alpha: 1), soft = UIColor(white: 0.42, alpha: 1)
        func put(_ text: String, _ x: CGFloat, _ y: CGFloat, _ size: CGFloat, _ weight: UIFont.Weight = .regular, _ color: UIColor? = nil) {
            (text as NSString).draw(at: CGPoint(x: x, y: y), withAttributes: [
                .font: UIFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color ?? ink,
            ])
        }
        func box(_ rect: CGRect, _ color: UIColor, _ radius: CGFloat) {
            color.setFill()
            UIBezierPath(roundedRect: rect, cornerRadius: radius).fill()
        }
        put("Lighthouse", 24, 58, 17, .semibold)
        put(docs ? "Retry strategies" : "Uploads", 24, 96, 38, .bold)
        put(docs ? "When to try again, and when to stop" : "3 waiting, 1 on its way", 24, 144, 16, .regular, soft)
        box(searchBox, .white, 14)
        put(typed.isEmpty ? "Search" : typed, 40, 186, 16, .regular, typed.isEmpty ? soft : ink)
        for row in 0..<14 {
            let y = 244 + CGFloat(row) * 92
            box(CGRect(x: 24, y: y, width: size.width - 48, height: 80), .white, 18)
            box(CGRect(x: 40, y: y + 16, width: 48, height: 48), UIColor(hue: CGFloat(row) / 14, saturation: 0.35, brightness: 0.8, alpha: 1), 12)
            put(["Harbor at night.jpg", "Wool throw, moss.png", "Lamp 2.mov", "Notes.pdf"][row % 4], 104, y + 20, 17, .semibold)
            put(row == 0 ? "64 % · 12 s left" : "Waiting", 104, y + 43, 14, .regular, soft)
        }
    }

    // MARK: For the checks

    /// A label of UIKit's own, as nothing of the app's should know of it.
    private func tell(_ act: String) {
        if act != acts.last || act != "scroll" { acts.append(act) }
        if told == nil, let window = UIApplication.shared.connectedScenes.compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first {
            let label = UILabel(frame: CGRect(x: 0, y: 0, width: 2, height: 2))
            label.accessibilityIdentifier = "live-acts"
            label.isAccessibilityElement = true
            label.textColor = .clear
            window.addSubview(label)
            told = label
        }
        told?.accessibilityLabel = acts.suffix(40).joined(separator: "|")
    }
}
#endif
