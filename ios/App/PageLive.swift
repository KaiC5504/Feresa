import FeresaLink
import SwiftUI
import UIKit

/// A page's picture, ready to draw.
struct PagePhoto {
    let number: Int
    let page: String
    let image: UIImage
    /// In points of the page.
    let size: CGSize
    /// The page's own colours at its top and bottom edge, which go on behind the bars.
    let top: UIColor
    let bottom: UIColor
}

private nonisolated struct Drawn: Sendable {
    let image: UIImage
    let top: UIColor
    let bottom: UIColor

    @concurrent static func read(_ data: Data) async -> Drawn? {
        guard let image = UIImage(data: data)?.preparingForDisplay(), let whole = image.cgImage else { return nil }
        let line = max(whole.height / 200, 1)
        // Its margin at the left, as what stands in the middle says little of the page.
        func colour(_ y: Int) -> UIColor {
            var pixel = [UInt8](repeating: 0, count: 4)
            let strip = whole.cropping(to: CGRect(x: 0, y: y, width: line, height: line))
            pixel.withUnsafeMutableBytes { bytes in
                let context = CGContext(
                    data: bytes.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                    space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
                context?.interpolationQuality = .medium
                if let strip { context?.draw(strip, in: CGRect(x: 0, y: 0, width: 1, height: 1)) }
            }
            return UIColor(
                red: CGFloat(pixel[0]) / 255, green: CGFloat(pixel[1]) / 255, blue: CGFloat(pixel[2]) / 255, alpha: 1)
        }
        return Drawn(image: image, top: colour(0), bottom: colour(whole.height - line))
    }
}

/// The pictures of a session's pages as they come, and what goes back to the page, in its order.
@Observable final class PageLive {
    private(set) var photo: PagePhoto?
    /// Why the last touch did nothing.
    var trouble: String?
    /// Told how far the PC has scrolled the page that shows, or nil when it did not.
    @ObservationIgnored var scrolled: (CGFloat?) -> Void = { _ in }
    /// The last picture of each page, for turning back to it.
    @ObservationIgnored private var kept: [String: PagePhoto] = [:]
    @ObservationIgnored private var next: PagePicture?
    @ObservationIgnored private var reading = false
    @ObservationIgnored private var count = 0
    @ObservationIgnored private var page: String?
    @ObservationIgnored private var acts: OneByOne<Sent>?

    struct Sent {
        let page: String
        var act: PageAct
    }

    func start(_ model: Model, thread: String) {
        guard acts == nil else { return }
        acts = OneByOne(join: Self.join) { [weak self] sent in
            let trouble = await model.use(sent.page, of: thread, sent.act)
            guard let self else { return false }
            if sent.page == page {
                if trouble != nil { scrolled(nil) } else if case .scroll(_, _, _, let dy) = sent.act { scrolled(CGFloat(dy)) }
            }
            if self.trouble != trouble { self.trouble = trouble }
            return trouble == nil
        }
    }

    func send(_ act: PageAct, to page: String) { acts?.add(Sent(page: page, act: act)) }

    static func join(_ one: Sent, _ next: Sent) -> Sent? {
        guard one.page == next.page else { return nil }
        switch (one.act, next.act) {
        case (.type(let first), .type(let then)): return Sent(page: one.page, act: .type(text: first + then))
        case (.scroll(let x, let y, let dx, let dy), .scroll(_, _, let dx2, let dy2)):
            return Sent(page: one.page, act: .scroll(x: x, y: y, dx: dx + dx2, dy: dy + dy2))
        default: return nil
        }
    }

    /// Another page is turned to: its last picture stands until a new one comes.
    func turn(to page: String?) {
        guard page != self.page else { return }
        self.page = page
        photo = page.flatMap { kept[$0] }
    }

    func take(_ picture: PagePicture?) {
        guard let picture else { return }
        next = picture
        guard !reading else { return }
        reading = true
        Task {
            while let picture = next {
                next = nil
                guard let drawn = await Drawn.read(picture.data) else { continue }
                count += 1
                let photo = PagePhoto(
                    number: count, page: picture.pageId, image: drawn.image,
                    size: CGSize(width: CGFloat(picture.width), height: CGFloat(picture.height)),
                    top: drawn.top, bottom: drawn.bottom)
                if kept.count > 5 { kept = [:] }
                kept[photo.page] = photo
                if page == nil || page == photo.page { self.photo = photo }
            }
            reading = false
        }
    }
}
