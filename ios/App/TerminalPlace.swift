import SwiftUI

/// The session's terminals.
struct TerminalPlace: View {
    let thread: String
    @Binding var barFolded: Bool

    var body: some View {
        Color.page.ignoresSafeArea()
    }
}
