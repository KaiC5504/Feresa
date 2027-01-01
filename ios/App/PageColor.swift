import SwiftUI
import UIKit

/// iOS's own colours for a page. As everywhere on iOS the last one holds, also when the sheet is swiped away.
struct ColorAsk: View {
    let title: String
    let value: String
    /// Written as `#rrggbb`; nil while it is the one the page has.
    let chosen: (String?) -> Void
    let close: () -> Void

    var body: some View {
        Picker(title: title.isEmpty ? "Choose a colour" : title, start: UIColor(page: value) ?? .black) { color in
            let hex = color.pageHex
            chosen(hex == value.lowercased() ? nil : hex)
        }
        .ignoresSafeArea()
        .safeAreaInset(edge: .bottom, spacing: 0) {
            // Inside a sheet of ours, iOS leaves its own button out.
            Button("Done", action: close)
                .buttonStyle(WideButton(white: true))
                .padding(.init(top: 8, leading: 20, bottom: 12, trailing: 20))
        }
        .presentationDetents([.large])
        .presentationBackground(Color.sheet)
    }

    private struct Picker: UIViewControllerRepresentable {
        let title: String
        let start: UIColor
        let chosen: (UIColor) -> Void

        func makeCoordinator() -> Coordinator { Coordinator(self) }

        func makeUIViewController(context: Context) -> UIColorPickerViewController {
            let picker = UIColorPickerViewController()
            picker.supportsAlpha = false
            picker.selectedColor = start
            picker.title = title
            picker.delegate = context.coordinator
            return picker
        }

        func updateUIViewController(_ picker: UIColorPickerViewController, context: Context) { context.coordinator.of = self }

        final class Coordinator: NSObject, UIColorPickerViewControllerDelegate {
            var of: Picker
            init(_ of: Picker) { self.of = of }

            func colorPickerViewController(_ picker: UIColorPickerViewController, didSelect color: UIColor, continuously: Bool) {
                of.chosen(color)
            }
        }
    }
}

extension UIColor {
    convenience init?(page hex: String) {
        guard hex.count == 7, hex.first == "#", let all = UInt32(hex.dropFirst(), radix: 16) else { return nil }
        func part(_ shift: UInt32) -> CGFloat { CGFloat((all >> shift) & 0xff) / 255 }
        self.init(red: part(16), green: part(8), blue: part(0), alpha: 1)
    }

    /// The nearest in sRGB, as the phone has colours that a page's field does not.
    var pageHex: String {
        var (red, green, blue): (CGFloat, CGFloat, CGFloat) = (0, 0, 0)
        getRed(&red, green: &green, blue: &blue, alpha: nil)
        return "#" + [red, green, blue].map { String(format: "%02x", Int((min(max($0, 0), 1) * 255).rounded())) }.joined()
    }
}
