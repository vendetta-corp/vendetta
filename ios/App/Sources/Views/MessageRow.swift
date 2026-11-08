import MuxscopeKit
import SwiftUI
import UIKit

struct MessageRow: View, Equatable {
    @Environment(AppModel.self) private var model
    let message: Message
    /// The message this one replies to, when it is still in the chat.
    var target: Message?
    var latest: Bool
    var running: Bool
    /// The last of a run from the same sender: it carries the tail and the time.
    var lastInRun = true
    var reply: (Message) -> Void
    var open: (Message) -> Void
    var toggle: (() -> Void)? = nil
    /// A resolved question menu's thread: the pages of its question, shown as one.
    var thread: QuestionThread? = nil

    /// The owner's own message; one sent in their place shows as its sender's card.
    var owner: Bool { message.isOwn }

    /// A row redraws when what it shows changes, not whenever its chat does;
    /// its actions belong to the chat and change nothing it shows.
    nonisolated static func == (lhs: MessageRow, rhs: MessageRow) -> Bool {
        lhs.message == rhs.message && lhs.target == rhs.target && lhs.latest == rhs.latest
            && lhs.running == rhs.running && lhs.lastInRun == rhs.lastInRun
            && (lhs.toggle == nil) == (rhs.toggle == nil) && lhs.thread == rhs.thread
    }

    /// Question menus render as their own card, without a text bubble.
    private var cardOnly: Bool { message.format == .question && QuestionCard(message: message) != nil }

    /// Shown as a card whose text says the same: an answer receipt, or a
    /// question that takes no more answers.
    private var answerCard: Bool { message.answered != nil || message.isResolvedQuestion }

    var body: some View {
        HStack(alignment: .bottom, spacing: 0) {
            if owner { Spacer(minLength: 48) }
            VStack(alignment: owner ? .trailing : .leading, spacing: 4) {
                if owner, let page = message.page {
                    PageOrigin(title: page)
                }
                if let target {
                    ReplyQuote(message: target)
                }
                if let origin = message.origin {
                    OriginCard(message: message, origin: origin, toggle: toggle ?? { model.toggleCollapsed(message.id) })
                } else if message.isThinking == true {
                    ThinkingNote(text: message.text)
                } else if let timer = message.timer, !owner {
                    TimerCard(message: message, timer: timer)
                } else if message.alert != nil && !owner {
                    AlertBubble(message: message)
                } else if let answered = message.answered {
                    AnsweredCard(answered: answered, thread: thread)
                } else if message.isResolvedQuestion {
                    ResolvedQuestionView(thread: thread ?? QuestionThread(menus: [message], ending: .resolved))
                } else if !cardOnly {
                    bubble
                }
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
                // A prompt that needs the owner shows its mark wherever it is in a run.
                if lastInRun || message.receipt == .dropped || message.delivery == .failed { footer }
            }
            if !owner {
                // Beside the message being read aloud: a spinner while its
                // voice is prepared, then a live waveform.
                if model.speaker.isSpeaking(message.id) {
                    Group {
                        if model.speaker.loading {
                            ProgressView().controlSize(.small)
                        } else {
                            Image(systemName: "waveform")
                                .foregroundStyle(.tint)
                                .symbolEffect(.variableColor.iterative, isActive: !model.speaker.paused)
                        }
                    }
                    .padding(.leading, 6)
                    .padding(.bottom, lastInRun ? 22 : 6)
                    .transition(.scale.combined(with: .opacity))
                    .accessibilityLabel(model.speaker.loading ? "Preparing to read aloud" : "Reading aloud")
                }
                Spacer(minLength: 32)
            }
        }
        .contextMenu {
            Button { reply(message) } label: { Label("Reply", systemImage: "arrowshape.turn.up.left") }
            // The menu is built with the row, so it must not derive the spoken text.
            if message.mayBeSpoken {
                Button {
                    if !model.speaker.speak(message) { model.toast = .init(text: "Nothing to read aloud") }
                } label: {
                    Label("Listen", systemImage: "speaker.wave.2")
                }
            }
            if !message.text.isEmpty {
                if !answerCard {
                    Button { open(message) } label: { Label("Open in Reader", systemImage: "doc.text.magnifyingglass") }
                }
                Button { UIPasteboard.general.string = message.text } label: { Label("Copy", systemImage: "doc.on.doc") }
                // Holding a link opens this menu, so its links can be copied here.
                let links = message.webLinks
                if links.count == 1, let link = links.first {
                    Button { UIPasteboard.general.url = link } label: { Label("Copy Link", systemImage: "link") }
                } else if links.count > 1 {
                    Menu {
                        ForEach(links, id: \.self) { link in
                            Button(link.absoluteString) { UIPasteboard.general.url = link }
                        }
                    } label: {
                        Label("Copy Link", systemImage: "link")
                    }
                }
                ShareLink(item: message.text) { Label("Share", systemImage: "square.and.arrow.up") }
            }
            if message.receipt == .dropped, model.canResend(message) {
                Button { model.resendDropped(message) } label: { Label("Resend", systemImage: "arrow.clockwise") }
            }
            if message.offersSendAgain {
                Button { model.resend(message) } label: { Label("Send again", systemImage: "arrow.clockwise") }
            }
            if message.delivery == .failed {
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
        let content = MessageContent(
            message: message, active: latest && running, collapsed: model.isCollapsed(message.id),
            toggle: toggle ?? { model.toggleCollapsed(message.id) })
        if message.kind == .image || message.kind == .video || message.kind == .album, message.text.isEmpty {
            content
        } else if message.format == .progress {
            content
                .padding(12)
                .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
                        .strokeBorder(Color.app.opacity(latest && running ? 0.45 : 0.15), lineWidth: 1)
                )
        } else {
            content
                .padding(.horizontal, 13)
                .padding(.vertical, 9)
                .background(
                    owner
                        ? AnyShapeStyle(LinearGradient(
                            colors: [Color.app.opacity(0.85), Color.app],
                            startPoint: .top, endPoint: .bottom))
                        : AnyShapeStyle(Color(uiColor: .secondarySystemBackground)),
                    in: BubbleShape(owner: owner, tail: lastInRun)
                )
                .overlay {
                    // The final reply, the one that notifies, matters most.
                    if message.isFinal {
                        BubbleShape(owner: false, tail: lastInRun).stroke(Color.app, lineWidth: 1.5)
                    }
                }
                .foregroundStyle(owner ? Color.white : Color.primary)
                .tint(owner ? .white : .app)
                .environment(\.messageInk, owner ? MessageInk(text: .white, link: .white) : MessageInk())
        }
    }

    @ViewBuilder
    var footer: some View {
        HStack(spacing: 4) {
            if message.isHistory {
                Image(systemName: "clock.arrow.circlepath")
                    .accessibilityLabel("From the transcript")
            }
            // A timer's edits are its state, not changed words.
            if message.edited != nil && message.format != .progress && message.timer == nil { Text("edited") }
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
    /// Asking before sending again one Muxscope may already have.
    @State private var confirming = false

    var body: some View {
        // Once Muxscope took it, what the agent did with it says more.
        if let receipt = message.receipt, [.queued, .delivered, .accepted].contains(message.delivery) {
            ReceiptMark(message: message, receipt: receipt)
        } else {
            local
        }
    }

    @ViewBuilder private var local: some View {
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
        case .failed where message.refusal != nil:
            // Refused for its project machine before anything reached it: the
            // worker's sentence, never a resend.
            Label(message.error ?? "Not sent", systemImage: "exclamationmark.circle.fill")
                .foregroundStyle(.red)
                .accessibilityIdentifier("delivery-refused")
        case .failed:
            let unconfirmed = message.error == ChatState.unconfirmed
            Button {
                if unconfirmed { confirming = true } else { model.resend(message) }
            } label: {
                Label(message.error ?? "Not sent", systemImage: "exclamationmark.circle.fill")
                    .foregroundStyle(.red)
            }
            .buttonStyle(.plain)
            .accessibilityHint(unconfirmed ? "Asks to send it again or discard it" : "Sends it again")
            .accessibilityIdentifier("delivery-failed")
            .confirmationDialog("Send this again?", isPresented: $confirming, titleVisibility: .visible) {
                Button("Send Again") { model.resend(message) }
                Button("Discard", role: .destructive) { model.discard(message) }
            } message: {
                Text("The connection dropped before Muxscope confirmed it, so it may have it already. If it does, it shows here once the app reconnects.")
            }
        case .none:
            EmptyView()
        }
    }
}

/// What became of a prompt Muxscope took: waiting for the agent, read, or
/// dropped, which the owner may send again as a new message.
struct ReceiptMark: View {
    @Environment(AppModel.self) private var model
    let message: Message
    let receipt: WireReceipt

    var body: some View {
        switch receipt {
        case .waiting:
            mark("Waiting", "clock").accessibilityIdentifier("receipt-waiting")
        case .read:
            mark("Read", "checkmark.circle.fill").accessibilityIdentifier("receipt-read")
        case .dropped:
            HStack(spacing: 6) {
                mark("Not delivered", "exclamationmark.circle.fill")
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("receipt-dropped")
                let enabled = model.canResend(message)
                Button { model.resendDropped(message) } label: {
                    Text("Resend")
                        .fixedSize()
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(enabled ? AnyShapeStyle(.tint) : AnyShapeStyle(.tertiary))
                        .padding(.vertical, 6)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!enabled)
                    .accessibilityHint("Sends its text again as a new message")
                    .accessibilityIdentifier("receipt-resend")
            }
        }
    }

    private func mark(_ text: String, _ symbol: String) -> some View {
        HStack(spacing: 3) {
            Image(systemName: symbol)
            // Whole words, however narrow the bubble.
            Text(text).fixedSize()
        }
        .accessibilityElement(children: .combine)
    }
}

/// A prompt someone else sent in the owner's place: a card labeled with its
/// sender, whose name opens the sender's chat, about four lines tall until
/// opened. No delivery marks, receipts, or Resend: it is not the owner's.
struct OriginCard: View {
    @Environment(AppModel.self) private var model
    let message: Message
    let origin: WireOrigin
    var toggle: () -> Void
    /// The text's height laid out whole.
    @State private var full: CGFloat = 0
    @ScaledMetric(relativeTo: .body) private var clamp: CGFloat = 92

    var body: some View {
        // Cards start closed, so the collapsed list records those opened.
        let open = model.isCollapsed(message.id)
        // Until laid out, a long text is taken to need clamping, so the card does not jump.
        let long = full > 0 ? full > clamp + 4 : message.text.count > 220
        let clamped = !open && long
        VStack(alignment: .leading, spacing: 6) {
            label
            if clamped {
                // Its first lines: a still scroll view starts at the top, however
                // tall the text is, and its links still take taps.
                ScrollView(.vertical) { text.frame(maxWidth: .infinity, alignment: .leading) }
                    // The chat's own scroll view keeps to its end; this one starts at the top.
                    .defaultScrollAnchor(.top)
                    .scrollDisabled(true)
                    .frame(height: clamp)
                    .mask {
                        LinearGradient(
                            stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.62), .init(color: .clear, location: 1)],
                            startPoint: .top, endPoint: .bottom)
                    }
            } else {
                text
            }
            if open ? long : clamped {
                MoreButton(title: open ? "Show less" : "Show more", expand: !open, action: toggle)
            }
        }
        .padding(.horizontal, 13)
        .padding(.vertical, 10)
        .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.secondary.opacity(0.25), lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(origin.title)
        .accessibilityIdentifier("origin-\(message.id)")
    }

    /// The text laid out whole, measured.
    private var text: some View {
        MessageContent(message: message, active: false)
            .fixedSize(horizontal: false, vertical: true)
            .background {
                GeometryReader { proxy in Color.clear.preference(key: OriginHeight.self, value: proxy.size.height) }
            }
            // The tallest seen for this text: a clipped layout may report the clip.
            .onPreferenceChange(OriginHeight.self) { full = max(full, $0) }
            .onChange(of: message.text) { full = 0 }
    }

    private var label: some View {
        let (lead, name) = origin.label
        return HStack(spacing: 5) {
            Image(systemName: Self.symbol(origin.kind))
            Text(lead)
            if let name {
                if let topic = origin.topic, model.listing.topics[topic] != nil {
                    Button {
                        Haptics.select()
                        model.push(.topic(topic))
                    } label: {
                        Text(name).fontWeight(.semibold).foregroundStyle(Color.app)
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Opens its chat")
                    .accessibilityIdentifier("origin-sender")
                } else {
                    Text(name).fontWeight(.semibold)
                }
            }
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(.secondary)
        .lineLimit(1)
    }

    static func symbol(_ kind: WireOriginKind) -> String {
        switch kind {
        case .worker: "person.2.fill"
        case .agent: "apple.terminal"
        case .schedule: "calendar.badge.clock"
        case .dictation: "mic.fill"
        case .person: "person.fill"
        }
    }
}

/// An origin card's text laid out whole.
private struct OriginHeight: PreferenceKey {
    static let defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = max(value, nextValue()) }
}

/// Above an owner's message sent from an agent's page: which page.
struct PageOrigin: View {
    let title: String

    var body: some View {
        Label {
            Text("from \(title)").lineLimit(1)
        } icon: {
            Image(systemName: "doc.richtext")
        }
        .labelStyle(.titleAndIcon)
        .font(.caption2.weight(.medium))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 4)
        .accessibilityLabel("Sent from the page \(title)")
        .accessibilityIdentifier("page-origin")
    }
}

struct ReplyQuote: View {
    let message: Message

    var body: some View {
        HStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 2).fill(Color.app).frame(width: 3)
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
    /// Collapsed long messages show about this much; they start expanded.
    static let excerpt = 1_200
    static let progressExcerpt = 500

    let message: Message
    var active: Bool
    var collapsed = false
    /// Nil where a message cannot collapse, such as the reader and sheets.
    var toggle: (() -> Void)?
    /// A page one of its links names, open full screen.
    @State private var opening: PageRef?
    @Environment(\.openReference) private var openReference

    var body: some View {
        content
            .environment(\.openPageLink, pageLinks)
            .fullScreenCover(item: $opening) { PageViewer(page: $0, topic: message.topic) }
    }

    /// Its links to the pages it carries open them in the app, as the server's
    /// `?page=` links and the pages' `file://` paths name them; its reference
    /// links open the chat and reply they name, with the chats its `refs` say.
    private var pageLinks: (@MainActor (URL) -> Bool)? {
        let pages = message.blobs.filter(\.isPage)
        let reference = openReference
        guard !pages.isEmpty || reference != nil else { return nil }
        let open = $opening
        let refs = message.refs
        return { url in
            if let target = Reference(url), let reference {
                reference(target, refs)
                return true
            }
            guard let blob = PageLink.page(url, in: pages) else { return false }
            open.wrappedValue = PageRef(blob)
            return true
        }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch message.kind {
            case .image, .video, .album:
                ImageGrid(blobs: message.blobs, message: message)
                if !message.text.isEmpty { RichText(Linkify.plain(message.text)) }
            case .audio:
                // An agent's audio file: its name titles it, the link's text under it.
                if let blob = message.blobs.first { AudioFileRow(blob: blob, label: message.text, message: message) }
            case .speech, .voice:
                if let blob = message.blobs.first { AudioBubble(blob: blob, owner: message.from == .owner) }
                if let transcript = message.transcript, !transcript.isEmpty {
                    VoiceTranscript(text: transcript, collapsed: collapsed, toggle: toggle)
                }
                if !message.text.isEmpty { RichText(Linkify.plain(message.text)) }
            case .document:
                if let blob = message.blobs.first { DocumentBubble(blob: blob) }
                if !message.text.isEmpty { RichText(Linkify.plain(message.text)) }
            case .text:
                text
                // A history copy of a reply carries its photos and videos.
                if !message.media.isEmpty { ImageGrid(blobs: message.media, message: message) }
                ForEach(message.blobs.filter(\.isAudioFile)) { blob in
                    AudioFileRow(blob: blob, label: "", message: message)
                }
                if let marks = message.marks, !marks.isEmpty { MarkedReply(message: message, marks: marks) }
                // Interactive pages the agent linked travel with its reply.
                ForEach(message.blobs.filter { $0.mime == "text/html" }) { page in
                    PageCard(blob: page, topic: message.topic)
                }
            }
        }
    }

    @ViewBuilder
    var text: some View {
        switch message.format {
        case .markdown:
            MarkdownView(text: message.text, limit: Self.excerpt, collapsed: collapsed, toggle: toggle)
        case .progress:
            ProgressContent(message: message, active: active, collapsed: collapsed, toggle: toggle)
        case .styled:
            long { RichText(styled($0, bold: message.bold)) }
        case .question:
            if QuestionCard(message: message) == nil {
                long { RichText(Linkify.plain($0)) }
            }
        case .plain:
            long { RichText(Linkify.plain($0)) }
        }
    }

    /// The start of a long plain message, with a control that opens all of it.
    @ViewBuilder
    func long(_ content: (String) -> RichText) -> some View {
        if let toggle, message.text.count > Self.excerpt + 200 {
            VStack(alignment: .leading, spacing: 8) {
                content(collapsed ? String(message.text.prefix(Self.excerpt)) + "…" : message.text)
                MoreButton(title: collapsed ? "Show more" : "Show less", expand: collapsed, action: toggle)
            }
        } else {
            content(message.text)
        }
    }
}

/// A voice note's transcription, under its waveform.
struct VoiceTranscript: View {
    var text: String
    var collapsed: Bool
    var toggle: (() -> Void)?
    static let excerpt = 280

    var body: some View {
        let long = toggle != nil && text.count > Self.excerpt + 60
        VStack(alignment: .leading, spacing: 4) {
            Text(long && collapsed ? String(text.prefix(Self.excerpt)) + "…" : text)
                .font(.subheadline)
                .opacity(0.9)
                .fixedSize(horizontal: false, vertical: true)
            if long {
                MoreButton(title: collapsed ? "Show more" : "Show less", expand: collapsed, action: toggle)
            }
        }
        .frame(maxWidth: 260, alignment: .leading)
        .accessibilityLabel("Transcription: \(text)")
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
    var result = (try? AttributedString(value, including: \.uiKit)) ?? AttributedString(text)
    Linkify.apply(&result)
    return result
}

extension UIFont {
    func withTraits(_ traits: UIFontDescriptor.SymbolicTraits) -> UIFont {
        guard let descriptor = fontDescriptor.withSymbolicTraits(traits) else { return self }
        return UIFont(descriptor: descriptor, size: 0)
    }
}

/// Live commentary and reasoning, with the plan as a checklist.
struct ProgressContent: View {
    let message: Message
    var active: Bool
    var collapsed = false
    var toggle: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                if active {
                    WorkingDots()
                    Text("Working").font(.caption.weight(.semibold))
                } else {
                    Image(systemName: "checkmark.circle").font(.caption.weight(.semibold))
                    Text("Progress").font(.caption.weight(.semibold))
                }
            }
            .foregroundStyle(active ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
            if !message.text.isEmpty {
                MarkdownView(
                    text: message.text, dimQuotes: true, limit: MessageContent.progressExcerpt, tail: true,
                    collapsed: collapsed, toggle: toggle)
            }
            if let plan = message.plan {
                PlanView(plan: plan)
            } else if let footer = message.footer {
                Text(styled(footer.text, bold: footer.bold))
                    .font(.callout)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(uiColor: .tertiarySystemBackground), in: RoundedRectangle(cornerRadius: 10))
            }
        }
    }
}

/// Three dots that rise in turn while an agent works.
struct WorkingDots: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(minimumInterval: 0.12, paused: reduceMotion)) { context in
            let phase = context.date.timeIntervalSinceReferenceDate * 3
            HStack(spacing: 3) {
                ForEach(0..<3) { index in
                    Circle()
                        .frame(width: 5, height: 5)
                        .offset(y: reduceMotion ? 0 : -2.5 * max(0, sin(phase - Double(index) * 0.8)))
                }
            }
        }
        .frame(height: 10)
        .accessibilityHidden(true)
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
                        RichText(styled(message.text, bold: message.bold))
                    case .plain, .question:
                        RichText(Linkify.plain(message.text))
                    }
                }
                .textSelection(.enabled)
                .environment(\.selectableText, true)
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

/// The agent's thinking: dimmed, under its own label beside a thin rule, and
/// folded to a few lines until tapped, so it never reads as a reply.
struct ThinkingNote: View {
    let text: String
    @State private var open = false
    @Environment(\.chatScroll) private var scroll

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            RoundedRectangle(cornerRadius: 1)
                .fill(Color.purple.opacity(0.35))
                .frame(width: 2)
            VStack(alignment: .leading, spacing: 4) {
                Label("Thinking", systemImage: "brain")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Color.purple.opacity(0.85))
                Text(RenderedMarkdown.inline(text))
                    .font(.callout)
                    .italic()
                    .foregroundStyle(.secondary)
                    .lineLimit(open ? nil : 3)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, 4)
        .padding(.leading, 4)
        // A tap anywhere on it opens or closes it.
        .contentShape(Rectangle())
        .onTapGesture {
            scroll?.holdPlace()
            withAnimation(.snappy) { open.toggle() }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAction(named: open ? "Collapse" : "Expand") {
            scroll?.holdPlace()
            open.toggle()
        }
    }
}
