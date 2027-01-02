import FeresaLink
import SwiftUI

extension Ask {
    /// Set for a command Feresa itself held, which a separate Claude then reads for the owner.
    var held: HeldCommand? { if case .permission(_, _, _, _, let held) = kind { held } else { nil } }

    /// What that Claude said once it has read the command.
    var advice: (verdict: HeldVerdict, why: String)? {
        if case .said(let verdict, let why)? = held?.check { (verdict, why) } else { nil }
    }

    var isAdvisedAgainst: Bool { advice?.verdict == .dontAllow }

    /// Whether `HeldLead` has anything to say of it.
    var hasLead: Bool {
        switch held?.check {
        case .said: true
        // Of no use any more once it is decided.
        case .reading, .failed: state == .pending
        case .unknown, nil: false
        }
    }
}

extension HeldVerdict {
    var words: String {
        switch self {
        case .looksFine: "looks fine"
        case .dontAllow: "don't allow it"
        case .notSure: "not sure"
        }
    }

    var color: Color {
        switch self {
        case .looksFine: .added
        case .dontAllow: .failed
        case .notSure: .moon
        }
    }

    var tint: Color { color.opacity(self == .dontAllow ? 0.12 : 0.09) }
}

/// What leads the card of a held command: Claude's verdict, or quietly that there is none yet.
struct HeldLead: View {
    let ask: Ask
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        Group {
            if let advice = ask.advice {
                said(advice.verdict, advice.why)
            } else if case .failed(let problem)? = ask.held?.check, !model.rereading.contains(ask.itemId) {
                failed(problem)
            } else {
                reading
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func said(_ verdict: HeldVerdict, _ why: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 9) {
                mark
                Text("Claude: \(verdict.words)").type(18, .semibold).foregroundStyle(verdict.color)
            }
            Text(why).type(15.5).foregroundStyle(Color.text1)
            if ask.state == .pending {
                Text("Claude can be wrong. You decide.").type(13.5).foregroundStyle(Color.text2).padding(.top, 1)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var reading: some View {
        HStack(spacing: 9) {
            if still {
                mark
            } else {
                mark.phaseAnimator([false, true]) { mark, dim in
                    mark.opacity(dim ? 0.45 : 1)
                } animation: { _ in .easeInOut(duration: 0.8) }
            }
            Text("A separate Claude is reading this…").type(15).foregroundStyle(Color.text2)
        }
        .accessibilityElement(children: .combine)
    }

    private func failed(_ problem: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 9) {
                mark
                Text("Claude could not check this").type(15.5, .medium)
            }
            Text(model.rereadTrouble[ask.itemId] ?? problem).type(15).foregroundStyle(Color.text2)
            Button("Try again") { Task { await model.checkAgain(ask) } }
                .buttonStyle(ChipButton())
                .disabled(model.isAway(ask.threadId))
                .padding(.top, 3)
        }
    }

    private var mark: some View { ClaudeMark().fill(Color.claude).frame(width: 16, height: 16).accessibilityHidden(true) }
}

/// `HeldLead` across the top of a card with round corners.
struct HeldTop: View {
    let ask: Ask
    let inset: CGFloat
    let radius: CGFloat

    var body: some View {
        if ask.hasLead {
            HeldLead(ask: ask)
                .padding(.horizontal, inset)
                .padding(.vertical, 14)
                .background(
                    ask.advice?.verdict.tint ?? .clear,
                    in: UnevenRoundedRectangle(topLeadingRadius: radius, topTrailingRadius: radius, style: .continuous))
                .overlay(alignment: .bottom) { Rectangle().fill(Color.hair).frame(height: 1) }
        }
    }
}

/// The command and why it waits, folded once Claude's verdict leads the card.
struct HeldMatter: View {
    let ask: Ask
    let text: String
    @Binding var open: Bool
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        if ask.advice == nil {
            CommandText(text: text)
        } else {
            VStack(alignment: .leading, spacing: 4) {
                Button { withAnimation(still ? nil : .glide) { open.toggle() } } label: {
                    HStack(spacing: 8) {
                        Icon(.chevron, size: 16).rotationEffect(.degrees(open ? 90 : 0))
                        Text("The command, and why Feresa held it").multilineTextAlignment(.leading)
                    }
                    .type(15.5)
                    .foregroundStyle(Color.text2)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityValue(open ? "Open" : "Closed")
                if open { CommandText(text: text).transition(.opacity) }
            }
        }
    }
}

/// Claude's logo, as in apps/desktop/src/chat/ClaudeMark.tsx.
nonisolated struct ClaudeMark: Shape {
    private static let drawing = Path(outline: "M4.714 15.956 L9.432 13.308 L9.511 13.078 L9.432 12.95 L9.201 12.95 L8.412 12.902 L5.716 12.829 L3.379 12.732 L1.114 12.61 L0.543 12.489 L0.009 11.785 L0.064 11.432 L0.543 11.111 L1.229 11.171 L2.747 11.275 L5.024 11.432 L6.675 11.53 L9.122 11.785 L9.511 11.785 L9.565 11.627 L9.432 11.53 L9.329 11.432 L6.973 9.836 L4.423 8.148 L3.087 7.176 L2.365 6.684 L2.001 6.223 L1.843 5.215 L2.498 4.493 L3.379 4.553 L3.603 4.614 L4.496 5.3 L6.402 6.776 L8.892 8.609 L9.256 8.913 L9.402 8.809 L9.42 8.737 L9.256 8.463 L7.902 6.017 L6.457 3.527 L5.813 2.495 L5.643 1.876 C5.583 1.621 5.54 1.409 5.54 1.147 L6.287 0.134 L6.7 0 L7.695 0.134 L8.114 0.498 L8.734 1.913 L9.735 4.141 L11.29 7.17 L11.745 8.069 L11.988 8.901 L12.079 9.156 L12.237 9.156 L12.237 9.01 L12.364 7.304 L12.601 5.209 L12.832 2.514 L12.911 1.755 L13.287 0.844 L14.034 0.352 L14.617 0.631 L15.096 1.317 L15.03 1.761 L14.744 3.612 L14.186 6.515 L13.821 8.457 L14.034 8.457 L14.277 8.215 L15.26 6.909 L16.912 4.845 L17.64 4.025 L18.49 3.121 L19.037 2.69 L20.069 2.69 L20.828 3.819 L20.488 4.985 L19.425 6.332 L18.545 7.474 L17.282 9.174 L16.493 10.534 L16.566 10.643 L16.754 10.625 L19.607 10.018 L21.149 9.738 L22.989 9.423 L23.821 9.811 L23.912 10.206 L23.584 11.013 L21.617 11.499 L19.31 11.961 L15.874 12.774 L15.831 12.805 L15.88 12.865 L17.428 13.011 L18.09 13.047 L19.711 13.047 L22.728 13.272 L23.517 13.794 L23.991 14.432 L23.912 14.917 L22.698 15.537 L21.058 15.148 L17.233 14.237 L15.922 13.909 L15.74 13.909 L15.74 14.019 L16.833 15.087 L18.836 16.897 L21.344 19.228 L21.471 19.805 L21.15 20.26 L20.81 20.212 L18.606 18.554 L17.756 17.807 L15.831 16.186 L15.704 16.186 L15.704 16.356 L16.147 17.006 L18.49 20.527 L18.612 21.608 L18.442 21.96 L17.835 22.173 L17.167 22.051 L15.795 20.127 L14.38 17.959 L13.239 16.016 L13.099 16.095 L12.425 23.35 L12.109 23.721 L11.381 24 L10.774 23.539 L10.452 22.792 L10.774 21.316 L11.162 19.392 L11.478 17.862 L11.763 15.961 L11.933 15.33 L11.921 15.288 L11.781 15.306 L10.349 17.273 L8.169 20.218 L6.445 22.063 L6.032 22.227 L5.316 21.857 L5.382 21.195 L5.783 20.606 L8.169 17.57 L9.608 15.688 L10.537 14.602 L10.531 14.444 L10.476 14.444 L4.138 18.56 L3.008 18.706 L2.523 18.25 L2.583 17.504 L2.814 17.261 L4.721 15.949 Z")

    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 24
        return Self.drawing.applying(CGAffineTransform(scaleX: unit, y: unit))
    }
}
