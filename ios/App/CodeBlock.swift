import SwiftUI

/// Code under a head with its language and a button that copies it.
struct CodeBlock: View {
    let code: String
    let language: String?
    @State private var copied = 0
    @State private var says = false

    var body: some View {
        let named = CodeName(language)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 9) {
                if named.isShell { Image(systemName: "terminal").type(13) }
                Text(named.name).type(14, .medium).lineLimit(1)
                Spacer(minLength: 8)
                Button(says ? "Copied" : "Copy") {
                    UIPasteboard.general.string = code
                    copied += 1
                }
                .buttonStyle(CopyButton())
                .accessibilityLabel(says ? "Copied" : "Copy code")
            }
            .foregroundStyle(Color.text2)
            .padding(.leading, 14)
            .padding(.trailing, 6)
            .frame(minHeight: 44)
            ScrollView(.horizontal) {
                Text(code)
                    .type(13.5, .regular, .monospaced)
                    .lineSpacing(4)
                    .foregroundStyle(Color(hex: 0xdddddd))
                    .padding(.init(top: 2, leading: 16, bottom: 14, trailing: 16))
            }
            .scrollIndicators(.hidden)
        }
        .background(Color(hex: 0x121212), in: .rect(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.hair2))
        .clipShape(.rect(cornerRadius: 12, style: .continuous))
        .task(id: copied) {
            guard copied > 0 else { return }
            says = true
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { says = false }
        }
    }
}

private struct CopyButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .type(14, .semibold)
            .foregroundStyle(Color(hex: 0x151515))
            .padding(.horizontal, 15)
            .frame(minHeight: 32)
            .background(Color.text1, in: .capsule)
            .padding(.vertical, 6)
            .contentShape(.rect)
            .modifier(Squash(pressed: configuration.isPressed))
    }
}

/// What a code block's head says for the name its fence gives, as in the window's `CodeBlock.tsx`.
private struct CodeName {
    var name = ""
    var isShell = false

    init(_ given: String?) {
        // A fence can say more after the language.
        guard let given = given?.split(whereSeparator: \.isWhitespace).first.map(String.init) else { return }
        let small = given.lowercased()
        isShell = Self.shells.contains(small)
        name = Self.names[small] ?? (Self.plain.contains(small) ? small.capitalized : given)
    }

    private static let shells: Set = [
        "bash", "sh", "shell", "zsh", "console", "bat", "batch", "cmd", "powershell", "ps1", "pwsh",
    ]
    private static let plain: Set = [
        "bash", "c", "diff", "dockerfile", "go", "java", "kotlin", "markdown", "python", "ruby", "rust", "swift",
    ]
    private static let names = [
        "bat": "Command Prompt", "batch": "Command Prompt", "cmd": "Command Prompt", "console": "Terminal",
        "sh": "Terminal", "shell": "Terminal", "zsh": "Zsh", "powershell": "PowerShell", "ps1": "PowerShell",
        "pwsh": "PowerShell", "cpp": "C++", "c++": "C++", "cc": "C++", "hpp": "C++", "h": "C", "csharp": "C#",
        "cs": "C#", "c#": "C#", "css": "CSS", "docker": "Dockerfile", "golang": "Go", "html": "HTML", "ini": "INI",
        "toml": "TOML", "javascript": "JavaScript", "js": "JavaScript", "mjs": "JavaScript", "jsx": "JSX",
        "json": "JSON", "kt": "Kotlin", "md": "Markdown", "py": "Python", "rb": "Ruby", "rs": "Rust", "sql": "SQL",
        "svg": "SVG", "ts": "TypeScript", "typescript": "TypeScript", "tsx": "TSX", "xml": "XML", "yaml": "YAML",
        "yml": "YAML",
    ]
}
