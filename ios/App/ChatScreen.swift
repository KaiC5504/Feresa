import FeresaLink
import SwiftUI

struct ChatScreen: View {
    let thread: String
    @Environment(Model.self) private var model
    @State private var trouble: String?
    @State private var loadingOlder = false

    var body: some View {
        let page = model.chat(thread)
        ScrollView {
            if let page {
                LazyVStack(alignment: .leading, spacing: 16) {
                    if page.firstItem > 0 {
                        ProgressView().frame(maxWidth: .infinity).onAppear(perform: older).id("older")
                    }
                    ForEach(page.rows, id: \.id) { RowView(row: $0) }
                    if page.mark == .running {
                        HStack(spacing: 10) {
                            StatusMark(kind: .running)
                            Text("Working…").font(.system(size: 15)).foregroundStyle(Color.frost)
                        }
                    }
                }
                .padding(.horizontal, 18)
                .padding(.vertical, 12)
            } else {
                Text(trouble ?? (model.away ? "Can't reach your PC, and this chat is not saved on your iPhone." : "Opening…"))
                    .foregroundStyle(Color.text2)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.init(top: 180, leading: 40, bottom: 0, trailing: 40))
            }
        }
        .defaultScrollAnchor(page == nil ? .top : .bottom)
        .background(Color.page)
        .safeAreaInset(edge: .top, spacing: 0) { if let words = linkWords { LinkLine(words: words) } }
        .chatBar(title: page?.title ?? "", project: page?.project ?? "", mark: page?.mark.kind)
        .task { trouble = await model.open(thread) }
        .onDisappear { model.close(thread) }
    }

    private var linkWords: String? {
        switch model.home.link {
        case .connected, .unpaired: nil
        case .connecting: "Reconnecting…"
        case .away: "Can't reach your PC"
        }
    }

    private func older() {
        guard !loadingOlder else { return }
        loadingOlder = true
        Task {
            await model.older(thread)
            loadingOlder = false
        }
    }
}

private struct LinkLine: View {
    let words: String

    var body: some View {
        Text(words)
            .font(.system(size: 13.5, weight: .medium))
            .foregroundStyle(Color.text2)
            .padding(.horizontal, 14)
            .frame(height: 30)
            .background(Color.raised, in: .capsule)
            .overlay(Capsule().strokeBorder(Color.hair2))
            .padding(.vertical, 6)
            .transition(.opacity)
    }
}

extension View {
    /// The chat's title at the left, beside the system's own back button so that its swipe keeps working.
    func chatBar(title: String, project: String, mark: StatusMark.Kind?) -> some View {
        navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    VStack(alignment: .leading, spacing: 0) {
                        Text(title).font(.system(size: 17, weight: .semibold))
                        Text(project).font(.system(size: 13.5)).foregroundStyle(Color.text3)
                    }
                    .lineLimit(1)
                    .frame(maxWidth: 250, alignment: .leading)
                    .fixedSize()
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isHeader)
                }
                .sharedBackgroundVisibility(.hidden)
                ToolbarItem(placement: .topBarTrailing) {
                    if let mark { StatusMark(kind: mark) }
                }
                .sharedBackgroundVisibility(.hidden)
            }
    }
}

private struct RowView: View {
    let row: Row

    var body: some View {
        switch row.body {
        case .you(let text, let pictures, let files, let queued):
            YouRow(text: text, pictures: Int(pictures), files: files, queued: queued)
        case .reply(let text, _): MarkdownText(text: text)
        case .steps(let steps): StepsRow(title: row.title, steps: steps)
        case .ask(let ask): AskCard(ask: ask)
        case .notice(let text, let error):
            Text(text).font(.system(size: 15)).foregroundStyle(error ? Color.failed : .text3)
        case .unknown: Text(row.title).font(.system(size: 15)).foregroundStyle(Color.text3)
        }
    }
}

private struct YouRow: View {
    let text: String
    let pictures: Int
    let files: [String]
    let queued: Bool

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            if !text.isEmpty {
                Text(text)
                    .font(.system(size: 16))
                    .foregroundStyle(Color.text1)
                    .textSelection(.enabled)
                    .padding(.horizontal, 15)
                    .padding(.vertical, 10)
                    .background(Color.raised, in: .rect(cornerRadius: 20, style: .continuous))
            }
            ForEach(Array(files.enumerated()), id: \.offset) { _, file in
                Label(String(file.split(whereSeparator: { "/\\".contains($0) }).last ?? ""), systemImage: "doc")
            }
            if pictures > 0 { Label(pictures == 1 ? "1 picture" : "\(pictures) pictures", systemImage: "photo") }
            if queued { Text("Waiting for its turn") }
        }
        .font(.system(size: 14))
        .foregroundStyle(Color.text3)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.leading, 60)
    }
}

private struct StepsRow: View {
    let title: String
    let steps: [Step]
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.glide) { open.toggle() } } label: {
                HStack(spacing: 9) {
                    Image(systemName: "terminal").font(.system(size: 13)).frame(width: 17)
                    Text(title).lineLimit(2).multilineTextAlignment(.leading)
                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold))
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .frame(minHeight: 28)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "Open" : "Closed")
            if open {
                VStack(alignment: .leading, spacing: 9) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(step.title).foregroundStyle(step.state == .failed ? Color.failed : .text2)
                            if let detail = step.detail {
                                Text(detail).font(.system(size: 13, design: .monospaced)).lineLimit(3)
                            }
                        }
                    }
                }
                .padding(.leading, 26)
                .transition(.opacity)
            }
        }
        .font(.system(size: 15))
        .foregroundStyle(Color.text3)
    }
}
