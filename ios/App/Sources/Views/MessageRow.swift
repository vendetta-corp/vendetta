import MuxscopeKit
import SwiftUI
import UIKit

struct MessageRow: View {
    @Environment(AppModel.self) private var model
    let message: Message
    /// The message this one replies to, when it is still in the chat.
    var target: Message?
    var latest: Bool
    var running: Bool
    var reply: (Message) -> Void
    var open: (Message) -> Void

    var owner: Bool { message.from == .owner }

    var body: some View {
        HStack(alignment: .bottom, spacing: 0) {
            if owner { Spacer(minLength: 48) }
            VStack(alignment: owner ? .trailing : .leading, spacing: 4) {
                if let target {
                    ReplyQuote(message: target)
                }
                bubble
                if !message.buttons.isEmpty {
                    if let card = QuestionCard(message: message) {
                        QuestionCardView(card: card, message: message)
                    } else {
                        ChoiceButtons(message: message)
                    }
                }
                if message.replyPrompt {
                    Button {
                        reply(message)
                    } label: {
                        Label("Reply", systemImage: "arrowshape.turn.up.left.fill")
                            .font(.subheadline.weight(.semibold))
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("reply-prompt")
                }
                footer
            }
            if !owner { Spacer(minLength: 32) }
        }
        .contextMenu {
            Button { reply(message) } label: { Label("Reply", systemImage: "arrowshape.turn.up.left") }
            if !message.text.isEmpty {
                Button { UIPasteboard.general.string = message.text } label: { Label("Copy", systemImage: "doc.on.doc") }
                ShareLink(item: message.text) { Label("Share", systemImage: "square.and.arrow.up") }
            }
            if message.delivery == .failed {
                Button { model.resend(message) } label: { Label("Send again", systemImage: "arrow.clockwise") }
                Button(role: .destructive) { model.discard(message) } label: { Label("Discard", systemImage: "trash") }
            }
        }
        .simultaneousGesture(
            DragGesture(minimumDistance: 30)
                .onEnded { value in
                    if value.translation.width > 60, abs(value.translation.height) < 40 {
                        Haptics.select()
                        reply(message)
                    }
                }
        )
        .accessibilityIdentifier("message-\(message.id)")
    }

    @ViewBuilder
    var bubble: some View {
        let content = MessageContent(message: message, active: latest && running) { open(message) }
        if message.kind == .image || message.kind == .album, message.text.isEmpty {
            content
        } else {
            content
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(owner ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(Color(uiColor: .secondarySystemBackground)),
                            in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .foregroundStyle(owner ? Color.white : Color.primary)
                .tint(owner ? .white : .accentColor)
        }
    }

    @ViewBuilder
    var footer: some View {
        HStack(spacing: 4) {
            if message.edited != nil && message.format != .progress { Text("edited") }
            Text(message.date, format: .dateTime.hour().minute())
            if owner { DeliveryMark(message: message) }
        }
        .font(.caption2)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 4)
    }
}

struct DeliveryMark: View {
    @Environment(AppModel.self) private var model
    let message: Message

    var body: some View {
        switch message.delivery {
        case .sending:
            Image(systemName: "clock").accessibilityLabel("Sending")
        case .queued:
            Image(systemName: "checkmark").accessibilityLabel("Sent")
        case .delivered:
            Image(systemName: "checkmark.circle").accessibilityLabel("Delivered")
        case .accepted:
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).accessibilityLabel("Accepted")
        case .rejected:
            Image(systemName: "xmark.circle.fill").foregroundStyle(.red).accessibilityLabel("Rejected")
        case .failed:
            Button {
                model.resend(message)
            } label: {
                Label(message.error ?? "Not sent", systemImage: "exclamationmark.circle.fill")
                    .foregroundStyle(.red)
            }
            .buttonStyle(.plain)
            .accessibilityHint("Sends it again")
        case .none:
            EmptyView()
        }
    }
}

struct ReplyQuote: View {
    let message: Message

    var body: some View {
        HStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 2).fill(Color.accentColor).frame(width: 3)
            Text(message.preview.isEmpty ? "Message" : message.preview)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(2)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(Color(uiColor: .tertiarySystemBackground), in: RoundedRectangle(cornerRadius: 8))
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct MessageContent: View {
    /// Longer messages show an excerpt and open in the reader.
    static let excerpt = 1_200
    static let progressExcerpt = 500

    let message: Message
    var active: Bool
    var more: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch message.kind {
            case .image, .album:
                ImageGrid(blobs: message.blobs)
                if !message.text.isEmpty { Text(message.text).textSelection(.enabled) }
            case .audio, .voice:
                if let blob = message.blobs.first { AudioBubble(blob: blob, owner: message.from == .owner) }
                if !message.text.isEmpty { Text(message.text) }
            case .document:
                if let blob = message.blobs.first { DocumentBubble(blob: blob) }
                if !message.text.isEmpty { Text(message.text) }
            case .text:
                text
            }
        }
    }

    @ViewBuilder
    var text: some View {
        switch message.format {
        case .markdown:
            MarkdownView(text: message.text, limit: Self.excerpt, more: more)
        case .progress:
            ProgressContent(message: message, active: active, more: more)
        case .styled:
            long { Text(styled($0, bold: message.bold)) }
        case .question:
            if QuestionCard(message: message) == nil {
                long { Text($0) }
            }
        case .plain:
            long { Text($0) }
        }
    }

    /// The start of a long plain message, with a control that opens all of it.
    @ViewBuilder
    func long(_ content: (String) -> Text) -> some View {
        if message.text.count > Self.excerpt + 200 {
            VStack(alignment: .leading, spacing: 8) {
                content(String(message.text.prefix(Self.excerpt)) + "…")
                MoreButton(title: "Show more", action: more)
            }
        } else {
            content(message.text)
        }
    }
}

/// Bold ranges are UTF-16 offsets, exactly as the server counts them.
func styled(_ text: String, bold: [[Int]]) -> AttributedString {
    let value = NSMutableAttributedString(string: text)
    let length = (text as NSString).length
    for range in bold where range.count == 2 && range[0] < range[1] && range[1] <= length {
        value.addAttribute(
            .font, value: UIFont.preferredFont(forTextStyle: .body).withTraits(.traitBold),
            range: NSRange(location: range[0], length: range[1] - range[0]))
    }
    return (try? AttributedString(value, including: \.uiKit)) ?? AttributedString(text)
}

extension UIFont {
    func withTraits(_ traits: UIFontDescriptor.SymbolicTraits) -> UIFont {
        guard let descriptor = fontDescriptor.withSymbolicTraits(traits) else { return self }
        return UIFont(descriptor: descriptor, size: 0)
    }
}

/// Live commentary and reasoning, with the todo footer.
struct ProgressContent: View {
    let message: Message
    var active: Bool
    var more: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if active {
                Label("Working", systemImage: "ellipsis")
                    .symbolEffect(.variableColor.iterative, options: .repeating)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            if !message.text.isEmpty {
                MarkdownView(text: message.text, dimQuotes: true, limit: MessageContent.progressExcerpt, tail: true, more: more)
            }
            if let footer = message.footer {
                Text(styled(footer.text, bold: footer.bold))
                    .font(.callout)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(uiColor: .tertiarySystemBackground), in: RoundedRectangle(cornerRadius: 10))
            }
        }
    }
}

/// A whole message, selectable, for text too long for its bubble.
struct MessageReader: View {
    let message: Message
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                Group {
                    switch message.format {
                    case .markdown, .progress:
                        MarkdownView(text: message.text, dimQuotes: message.format == .progress)
                    case .styled:
                        Text(styled(message.text, bold: message.bold))
                    case .plain, .question:
                        Text(message.text)
                    }
                }
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding()
            }
            .navigationTitle(message.format == .progress ? "Progress" : "Message")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .primaryAction) {
                    ShareLink(item: message.text)
                }
            }
        }
        .presentationDragIndicator(.visible)
    }
}

/// Native buttons for confirmations and other non-question menus.
struct ChoiceButtons: View {
    @Environment(AppModel.self) private var model
    let message: Message
    @State private var pressed: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(message.buttons.enumerated()), id: \.offset) { _, row in
                HStack(spacing: 6) {
                    ForEach(row, id: \.self) { button in
                        let role = ChoiceRole(button)
                        Button(role: role == .destructive ? .destructive : role == .cancel ? .cancel : nil) {
                            pressed = button.data
                            model.press(button, on: message)
                        } label: {
                            Text(button.text).frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.large)
                        .disabled(pressed != nil)
                        .accessibilityIdentifier("choice-\(button.text)")
                    }
                }
            }
        }
        .frame(maxWidth: 360)
        .onChange(of: message.buttons) { _, _ in pressed = nil }
    }
}
