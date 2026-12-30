import SwiftUI

/// The keys a phone's keyboard lacks. Ctrl holds for the next one, also when that is typed.
struct TerminalKeys: View {
    @Binding var ctrl: Bool
    let press: (String) -> Void

    var body: some View {
        HStack(spacing: 0) {
            key("esc", "Escape") { send(Keys.escape) }
            key("tab", "Tab") { send(Keys.tab) }
            key("ctrl", "Control", on: ctrl) { ctrl.toggle() }
                .accessibilityAddTraits(ctrl ? .isSelected : [])
            arrow(.back, "Left", .left)
            arrow(.up, "Up", .up)
            arrow(.down, "Down", .down)
            arrow(.forward, "Right", .right)
            Button { send(Keys.enter) } label: { Icon(.enter, size: 18) }
                .buttonStyle(KeyButton()).accessibilityLabel("Enter")
        }
        .padding(.horizontal, 6)
        // The row has to fit whatever the text size.
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
    }

    private func key(_ name: String, _ label: String, on: Bool = false, press: @escaping () -> Void) -> some View {
        Button(action: press) { Text(name).type(14.5, .medium) }
            .buttonStyle(KeyButton(on: on))
            .accessibilityLabel(label)
    }

    private func arrow(_ icon: IconName, _ label: String, _ arrow: Keys.Arrow) -> some View {
        Button { send(Keys.arrow(arrow, ctrl: ctrl)) } label: { Icon(icon, size: 18) }
            .buttonStyle(KeyButton())
            .buttonRepeatBehavior(.enabled)
            .accessibilityLabel(label)
    }

    private func send(_ key: String) {
        ctrl = false
        press(key)
    }
}

private struct KeyButton: ButtonStyle {
    var on = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(on ? Color.well : .text1)
            .lineLimit(1)
            .minimumScaleFactor(0.7)
            .frame(maxWidth: .infinity, minHeight: 40, maxHeight: 40)
            .background(on ? Color.text1 : .raised, in: .rect(cornerRadius: 12, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.hair) }
            .modifier(Squash(pressed: configuration.isPressed))
            .padding(.horizontal, 2.5)
            .padding(.vertical, 4)
            .contentShape(.rect)
    }
}
