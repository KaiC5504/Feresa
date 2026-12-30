import SwiftUI

/// The session's web pages.
struct BrowserPlace: View {
    let thread: String
    @Binding var barFolded: Bool

    var body: some View {
        Color.page.ignoresSafeArea()
    }
}
