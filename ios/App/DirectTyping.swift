import SwiftUI
import UIKit

/// How the keyboard is set for what is typed into.
struct TypingKind: Equatable {
    var keyboard: UIKeyboardType = .default
    var secret = false
    /// Words, which iOS may correct.
    var prose = false
    var enter: UIReturnKeyType = .default
}

/// The keyboard without a field of its own: each letter goes on as it is typed.
struct DirectTyping: UIViewRepresentable {
    let kind: TypingKind
    @Binding var active: Bool
    /// Another number starts the typing anew, as the cursor went elsewhere.
    var turn = 0
    let typed: (String) -> Void
    let delete: () -> Void
    let enter: () -> Void

    func makeUIView(context: Context) -> Field { Field() }

    func updateUIView(_ field: Field, context: Context) {
        (field.typed, field.remove, field.enter) = (typed, delete, enter)
        field.closed = { active = false }
        field.take(kind, turn: turn)
        // UIKit takes no change of the keyboard while SwiftUI draws.
        Task { field.show(active) }
    }

    final class Field: UITextField, UITextFieldDelegate {
        var typed: (String) -> Void = { _ in }
        var remove: () -> Void = {}
        var enter: () -> Void = {}
        var closed: () -> Void = {}
        private var kind: TypingKind?
        private var turn = 0
        /// What of the text has been passed on.
        private var passed = ""

        init() {
            super.init(frame: .zero)
            delegate = self
            alpha = 0.02
            tintColor = .clear
            textColor = .clear
            smartQuotesType = .no
            smartDashesType = .no
            smartInsertDeleteType = .no
            inlinePredictionType = .no
            accessibilityElementsHidden = true
            addTarget(self, action: #selector(changed), for: .editingChanged)
        }

        required init?(coder: NSCoder) { fatalError() }

        func take(_ new: TypingKind, turn: Int) {
            if turn != self.turn {
                self.turn = turn
                start()
            }
            guard new != kind else { return }
            kind = new
            keyboardType = new.keyboard
            returnKeyType = new.enter
            autocorrectionType = new.prose ? .default : .no
            spellCheckingType = new.prose ? .default : .no
            autocapitalizationType = new.prose ? .sentences : .none
            // Nothing here is a password iOS should offer to keep.
            textContentType = new.secret ? .oneTimeCode : nil
            isSecureTextEntry = new.secret
            start()
            if isFirstResponder { reloadInputViews() }
        }

        func show(_ on: Bool) {
            if on, !isFirstResponder { becomeFirstResponder() }
            if !on, isFirstResponder { resignFirstResponder() }
        }

        private func start() { (text, passed) = ("", "") }

        @objc private func changed() {
            // Letters still being picked, as for Chinese.
            guard markedTextRange == nil else { return }
            let now = text ?? ""
            let edit = TextEdit(from: passed, to: now)
            passed = now
            for _ in 0..<edit.deleted { remove() }
            if !edit.typed.isEmpty { typed(edit.typed) }
        }

        override func deleteBackward() {
            if (text ?? "").isEmpty { remove() }
            super.deleteBackward()
        }

        func textFieldShouldReturn(_ field: UITextField) -> Bool {
            start()
            enter()
            return false
        }

        func textFieldDidBeginEditing(_ field: UITextField) { start() }
        func textFieldDidEndEditing(_ field: UITextField) { closed() }
    }
}

/// A line of code or an address, which iOS leaves as it is typed.
struct CodeField: UIViewRepresentable {
    @Binding var text: String
    @Binding var active: Bool
    let prompt: String
    var kind = TypingKind()
    var mono = true
    /// Starts with all of it chosen, to be typed over.
    var picksAll = false
    let enter: () -> Void
    @ScaledMetric(relativeTo: .body) private var scale = 1.0

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextField {
        let field = UITextField()
        field.delegate = context.coordinator
        field.addTarget(context.coordinator, action: #selector(Coordinator.changed), for: .editingChanged)
        field.autocorrectionType = .no
        field.spellCheckingType = .no
        field.autocapitalizationType = .none
        field.smartQuotesType = .no
        field.smartDashesType = .no
        field.smartInsertDeleteType = .no
        field.inlinePredictionType = .no
        field.textColor = UIColor(Color.text1)
        field.tintColor = UIColor(Color.text1)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        return field
    }

    func updateUIView(_ field: UITextField, context: Context) {
        context.coordinator.of = self
        if field.text != text { field.text = text }
        let size = 16 * scale
        let font = mono ? UIFont.monospacedSystemFont(ofSize: size, weight: .regular) : .systemFont(ofSize: size)
        if field.font != font { field.font = font }
        if field.placeholder != prompt {
            field.attributedPlaceholder = NSAttributedString(
                string: prompt, attributes: [.foregroundColor: UIColor(Color.text3), .font: font])
        }
        field.accessibilityLabel = prompt
        if field.isSecureTextEntry != kind.secret || field.keyboardType != kind.keyboard {
            field.textContentType = kind.secret ? .oneTimeCode : nil
            field.isSecureTextEntry = kind.secret
            field.keyboardType = kind.keyboard
            if field.isFirstResponder { field.reloadInputViews() }
        }
        field.returnKeyType = kind.enter
        let active = active
        Task {
            if active, !field.isFirstResponder { field.becomeFirstResponder() }
            if !active, field.isFirstResponder { field.resignFirstResponder() }
        }
    }

    final class Coordinator: NSObject, UITextFieldDelegate {
        var of: CodeField?

        @objc func changed(_ field: UITextField) { of?.text = field.text ?? "" }

        func textFieldShouldReturn(_ field: UITextField) -> Bool {
            of?.enter()
            return false
        }

        func textFieldDidBeginEditing(_ field: UITextField) {
            of?.active = true
            guard of?.picksAll == true else { return }
            Task { field.selectAll(nil) }
        }

        func textFieldDidEndEditing(_ field: UITextField) { of?.active = false }
    }
}
