import FeresaLink
import SwiftUI

struct AwayCard: View {
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 11) {
                StatusMark(kind: .idle)
                Text(model.hasSeveral ? "Can't reach your devices" : "Can't reach your PC").type(17, .semibold)
                Spacer()
                if let seen = model.home.seenMs {
                    Text(lastSeen(seen)).type(14).foregroundStyle(Color.text3)
                }
            }
            Text(
                model.hasSeveral
                    ? "They may be asleep, off or without internet. Messages you send now go out when they are back."
                    : "It may be asleep, off or without internet. Messages you send now go out when it is back.")
                .type(15.5)
                .foregroundStyle(Color.text2)
        }
        .padding(16)
        .surface()
        .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
    }
}

/// The time today, or else the day.
func lastSeen(_ ms: Int64) -> String {
    let at = Date(timeIntervalSince1970: Double(ms) / 1000)
    return Calendar.current.isDateInToday(at)
        ? at.formatted(date: .omitted, time: .shortened) : at.formatted(.dateTime.day().month())
}

/// A message that is not with the PC yet.
struct WaitingEntry: View {
    let message: WaitingMessage
    @Environment(Model.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { model.path.append(.chat(thread: message.threadId)) } label: {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .firstTextBaseline, spacing: 11) {
                        Text(message.title.isEmpty ? "Chat" : message.title).type(17, .semibold).lineLimit(1)
                        Spacer(minLength: 0)
                        Text(model.place(message.project, of: message.threadId)).type(14).foregroundStyle(Color.text3).lineLimit(1)
                    }
                    if !message.text.isEmpty {
                        Text(message.text).type(15.5).foregroundStyle(Color.text2).lineLimit(3)
                            .multilineTextAlignment(.leading)
                    }
                    if message.pictures > 0 {
                        Label(message.pictures == 1 ? "1 picture" : "\(message.pictures) pictures", icon: .image, size: 17)
                            .type(14).foregroundStyle(Color.text3)
                    }
                    if message.videos > 0 {
                        Label(message.videos == 1 ? "1 video" : "\(message.videos) videos", icon: .file, size: 17)
                            .type(14).foregroundStyle(Color.text3)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(SurfaceButton())
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                WaitingWords(message: message).type(14).foregroundStyle(Color.text3)
                Spacer(minLength: 0)
                if message.canChange { WaitingButtons(message: message) }
            }
            .padding(.top, 8)
            .padding(.bottom, message.canChange ? -6 : 0)
        }
        .padding(16)
        .surface()
        .padding(.init(top: 8, leading: 16, bottom: 0, trailing: 16))
    }
}
