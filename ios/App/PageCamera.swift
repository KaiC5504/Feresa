import SwiftUI
import UIKit

/// iOS's own camera, for one photo.
struct CameraPage: UIViewControllerRepresentable {
    /// Nil when the owner went back.
    let taken: (UIImage?) -> Void

    static var isThere: Bool { UIImagePickerController.isSourceTypeAvailable(.camera) }

    func makeCoordinator() -> Coordinator { Coordinator(taken: taken) }

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let camera = UIImagePickerController()
        camera.sourceType = .camera
        camera.cameraCaptureMode = .photo
        camera.delegate = context.coordinator
        return camera
    }

    func updateUIViewController(_ camera: UIImagePickerController, context: Context) {}

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let taken: (UIImage?) -> Void
        init(taken: @escaping (UIImage?) -> Void) { self.taken = taken }

        func imagePickerController(_ camera: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            taken(info[.originalImage] as? UIImage)
        }

        func imagePickerControllerDidCancel(_ camera: UIImagePickerController) { taken(nil) }
    }
}

extension Files {
    /// Turned upright for good, as not every page reads which way a photo was held.
    @concurrent nonisolated static func taken(_ photo: UIImage) async throws -> Shares.Item {
        let format = UIGraphicsImageRendererFormat()
        (format.scale, format.opaque, format.preferredRange) = (1, true, .standard)
        let size = CGSize(width: photo.size.width * photo.scale, height: photo.size.height * photo.scale)
        let data = UIGraphicsImageRenderer(size: size, format: format).jpegData(withCompressionQuality: 0.9) { _ in
            photo.draw(in: CGRect(origin: .zero, size: size))
        }
        let words = DateFormatter()
        words.locale = Locale(identifier: "en_US_POSIX")
        words.dateFormat = "yyyy-MM-dd HH.mm.ss"
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let file = folder.appending(path: "Photo \(words.string(from: .now)).jpg")
        try data.write(to: file)
        return try await taken(file)
    }
}
