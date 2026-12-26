import SwiftUI

/// The pictures of a message, small and in lines of three.
struct PictureLines: View {
    let links: [PictureLink]

    var body: some View {
        VStack(alignment: .trailing, spacing: 6) {
            ForEach(Array(stride(from: 0, to: links.count, by: 3)), id: \.self) { from in
                HStack(spacing: 6) {
                    ForEach(links[from..<min(from + 3, links.count)]) { Thumbnail(link: $0) }
                }
            }
        }
    }
}

private struct Thumbnail: View {
    let link: PictureLink
    @Environment(Model.self) private var model
    @State private var image: UIImage?
    @State private var failed = false

    var body: some View {
        Button { model.shownPicture = link } label: {
            Color.raised
                .overlay {
                    if let image {
                        Image(uiImage: image).resizable().scaledToFill()
                    } else if failed {
                        Image(systemName: "photo").type(20).foregroundStyle(Color.text3)
                    }
                }
                .frame(width: 96, height: 96)
                .clipShape(.rect(cornerRadius: 16, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.hair))
        }
        .buttonStyle(SurfaceButton())
        .disabled(image == nil)
        .accessibilityLabel("Picture")
        // Again once the PC is back.
        .task(id: model.isCurrent(link.thread)) {
            guard image == nil else { return }
            image = await model.picture(link)
            failed = image == nil
        }
    }
}

struct PictureViewer: View {
    let link: PictureLink
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var image: UIImage?

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Color.black.ignoresSafeArea()
            if let image { Zoomed(image: image).ignoresSafeArea() }
            Button("Close", systemImage: "xmark") { dismiss() }
                .labelStyle(.iconOnly)
                .buttonStyle(RoundButton())
                .padding(16)
        }
        .foregroundStyle(Color.text1)
        .task { image = await model.picture(link) }
    }
}

/// Pinched and double-tapped as in Photos, which only a UIKit scroll view does.
private struct Zoomed: UIViewRepresentable {
    let image: UIImage

    func makeUIView(context: Context) -> ZoomView { ZoomView(image) }
    func updateUIView(_ view: ZoomView, context: Context) {}
}

private final class ZoomView: UIScrollView, UIScrollViewDelegate {
    private let picture: UIImageView
    private var fitted = CGSize.zero

    init(_ image: UIImage) {
        picture = UIImageView(image: image)
        super.init(frame: .zero)
        picture.isAccessibilityElement = true
        picture.accessibilityLabel = "Picture"
        addSubview(picture)
        delegate = self
        maximumZoomScale = 5
        showsVerticalScrollIndicator = false
        showsHorizontalScrollIndicator = false
        contentInsetAdjustmentBehavior = .never
        let twice = UITapGestureRecognizer(target: self, action: #selector(tappedTwice))
        twice.numberOfTapsRequired = 2
        addGestureRecognizer(twice)
    }

    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        if fitted != bounds.size, let size = picture.image?.size, size.width > 0, size.height > 0 {
            fitted = bounds.size
            zoomScale = 1
            let scale = min(bounds.width / size.width, bounds.height / size.height)
            picture.frame = CGRect(origin: .zero, size: CGSize(width: size.width * scale, height: size.height * scale))
            contentSize = picture.frame.size
        }
        contentInset = UIEdgeInsets(
            top: max(0, (bounds.height - picture.frame.height) / 2), left: max(0, (bounds.width - picture.frame.width) / 2),
            bottom: 0, right: 0)
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { picture }

    @objc private func tappedTwice(_ tap: UITapGestureRecognizer) {
        if zoomScale > 1 { return setZoomScale(1, animated: true) }
        let at = tap.location(in: picture)
        let size = CGSize(width: bounds.width / 2.5, height: bounds.height / 2.5)
        zoom(to: CGRect(x: at.x - size.width / 2, y: at.y - size.height / 2, width: size.width, height: size.height),
             animated: true)
    }
}
