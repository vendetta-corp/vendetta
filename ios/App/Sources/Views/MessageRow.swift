import VendettaKit
import SwiftUI
import UIKit

struct MessageRow: View, Equatable {
    @Environment(AppModel.self) private var model
    @Environment(\.hidesToolCalls) private var hidesToolCalls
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
    /// Where a permission dialog sits among the approvals next to it.
    var place: GroupPlace = .none
    /// Its text collapsed, as the chat passes it: read here, every row of a long
    /// chat would redraw when any one collapses. Nil reads it from the model.
    var collapsed: Bool? = nil
    /// The chat's share, in another person's chat: approvals stay the sharer's.
    var shared: WireSharedFrom? = nil
    /// Its chat is read-only, its worker out of reach: no answers to questions or approvals.
    var readOnly = false

    /// Whether its question's or approval's buttons show.
    private var buttons: Bool { !readOnly && message.showsButtons(shared: shared) }

    /// The owner's own message; one sent in their place shows as its sender's card.
    var owner: Bool { message.isOwn }

    /// A row redraws when what it shows changes, not whenever its chat does;
    /// its actions belong to the chat and change nothing it shows.
    nonisolated static func == (lhs: MessageRow, rhs: MessageRow) -> Bool {
        lhs.message == rhs.message && lhs.target == rhs.target && lhs.latest == rhs.latest
            && lhs.running == rhs.running && lhs.lastInRun == rhs.lastInRun
            && (lhs.toggle == nil) == (rhs.toggle == nil) && lhs.thread == rhs.thread && lhs.place == rhs.place
            && lhs.collapsed == rhs.collapsed && lhs.shared == rhs.shared && lhs.readOnly == rhs.readOnly
    }

    /// The card a message from someone else draws as, before any by its kind.
    enum Card: Equatable { case note, origin, other }

    static func card(_ message: Message) -> Card {
        message.note != nil ? .note : message.origin != nil && message.from == .owner ? .origin : .other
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
                } else if let item = message.progressItem {
                    ProgressItemQuote(text: item.text)
                }
                if Self.card(message) == .note, let note = message.note {
                    NoteCard(message: message, note: note)
                } else if let origin = message.origin, message.from == .owner {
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
                } else if message.format == .progressCard, let progress = message.progress {
                    ProgressCard(message: message, progress: progress).turnRule()
                } else if message.format == .progressUpdate, let update = message.progressUpdate {
                    ProgressUpdateLine(update: update).turnRule()
                } else if let secret = message.secret {
                    SecretCardView(card: secret, message: message)
                } else if let card = Approvals.card(message) {
                    ApprovalCardView(
                        card: card, message: message, place: place == .none ? .alone : place,
                        buttons: buttons)
                } else if !cardOnly {
                    bubble
                }
                if !message.buttons.isEmpty && message.approval == nil && message.secret == nil {
                    if let card = QuestionCard(message: message) {
                        QuestionCardView(card: card, message: message, reply: reply, buttons: buttons)
                    } else if !readOnly {
                        ChoiceButtons(message: message)
                    }
                }
                if message.replyPrompt && !readOnly {
                    Button {
                        reply(message)
                    } label: {
                        Label("Reply", systemImage: "arrowshape.turn.up.left.fill")
                            .font(.subheadline.weight(.semibold))
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("reply-prompt")
                }
                // A prompt that needs the owner, or that the owner took back, shows its mark wherever it is in a run.
                if lastInRun || [.dropped, .cancelled].contains(message.receipt) || message.delivery == .failed { footer }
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
                Spacer(minLength: 0)
            }
        }
        .contextMenu {
            // A note is between people: the agent never saw it, so nothing replies to it.
            if message.note == nil {
                Button { reply(message) } label: { Label("Reply", systemImage: "arrowshape.turn.up.left") }
            }
            // The menu is built with the row, so it must not derive the spoken text.
            if message.mayBeSpoken {
                Button {
                    let text = model.state.spokenText(message, toolCalls: !hidesToolCalls)
                    if !model.speaker.speak(message, text: text) { model.toast = .init(text: "Nothing to read aloud") }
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
        // A container: on iOS 27 an identifier on a group replaces its parts' own (option-1…).
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("message-\(message.id)")
    }

    @ViewBuilder
    var bubble: some View {
        let content = MessageContent(
            message: message, active: latest && running, collapsed: collapsed ?? model.isCollapsed(message.id),
            toggle: toggle ?? { model.toggleCollapsed(message.id) })
        if message.kind == .image || message.kind == .video || message.kind == .album, message.text.isEmpty {
            content
        } else if message.format == .progress || (!owner && message.step == true) {
            // A turn's working lines sit under a thin rule, quieter than its answer.
            content.turnRule()
        } else if owner {
            // Only the owner's prompts sit on a surface, a neutral one.
            content
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                .foregroundStyle(Quiet.ink)
        } else {
            // Answers sit on the page at reading width.
            content
                .foregroundStyle(Quiet.ink)
                .padding(.horizontal, 2)
                .frame(maxWidth: 680, alignment: .leading)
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
            if message.edited != nil && message.format != .progress && message.format != .progressUpdate && message.timer == nil {
                Text("edited")
            }
            Text(message.date, format: .dateTime.hour().minute())
            if owner { DeliveryMark(message: message) }
        }
        .font(Quiet.Fonts.time)
        .monospacedDigit()
        .foregroundStyle(Quiet.faint)
        .padding(.horizontal, 2)
    }
}

struct DeliveryMark: View {
    @Environment(AppModel.self) private var model
    let message: Message
    /// Asking before sending again one Vendetta may already have.
    @State private var confirming = false

    var body: some View {
        // Once Vendetta took it, what the agent did with it says more.
        if let receipt = message.receipt, [.queued, .delivered, .accepted].contains(message.delivery) {
            ReceiptMark(message: message, receipt: receipt)
        } else {
            local
        }
    }

    @ViewBuilder private var local: some View {
        switch message.delivery {
        case .sending:
            Image(systemName: "clock").accessibilityLabel("Sending").accessibilityIdentifier("delivery-sending")
        case .queued:
            Image(systemName: "checkmark").accessibilityLabel("Sent")
        case .delivered:
            Image(systemName: "checkmark.circle").accessibilityLabel("Delivered")
        case .accepted:
            Image(systemName: "checkmark.circle.fill").foregroundStyle(Quiet.live).accessibilityLabel("Accepted")
        case .rejected:
            RefusalMark(message: message)
        case .failed where message.refusal != nil:
            // Refused for its sandbox before anything reached it: the
            // worker's sentence, never a resend.
            Label(message.error ?? "Not sent", systemImage: "exclamationmark.circle.fill")
                .foregroundStyle(Quiet.alarm)
                .accessibilityIdentifier("delivery-refused")
        case .failed:
            let unconfirmed = message.error == ChatState.unconfirmed
            Button {
                if unconfirmed { confirming = true } else { model.resend(message) }
            } label: {
                Label(message.error ?? "Not sent", systemImage: "exclamationmark.circle.fill")
                    .foregroundStyle(Quiet.alarm)
            }
            .buttonStyle(.plain)
            .accessibilityHint(unconfirmed ? "Asks to send it again or discard it" : "Sends it again")
            .accessibilityIdentifier("delivery-failed")
            .confirmationDialog("Send this again?", isPresented: $confirming, titleVisibility: .visible) {
                Button("Send Again") { model.resend(message) }
                Button("Discard", role: .destructive) { model.discard(message) }
            } message: {
                Text("The connection dropped before Vendetta confirmed it. Sending it again is safe: if Vendetta already has it, it runs once.")
            }
        case .none:
            EmptyView()
        }
    }
}

/// A refused message's mark: tapped, it says why the worker refused it.
struct RefusalMark: View {
    let message: Message
    @State private var explaining = false

    var body: some View {
        Button { explaining = true } label: {
            Image(systemName: "xmark.circle.fill")
                .foregroundStyle(Quiet.alarm)
                // A finger-sized target around the small mark, without moving it.
                .padding(10)
                .contentShape(Rectangle())
                .padding(-10)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Not taken")
        .accessibilityHint("Shows why")
        .accessibilityIdentifier("delivery-rejected")
        .sheet(isPresented: $explaining) {
            RefusalSheet(message: message)
                .presentationDetents([.height(220), .large])
                .presentationDragIndicator(.visible)
        }
    }
}

/// Why the worker refused an owner message, as it said, and Send again where
/// the send can go again.
struct RefusalSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let message: Message

    /// The worker's reason, else what the mark says alone.
    static func reason(_ message: Message) -> String {
        message.reason ?? "The agent didn't take it"
    }

    private var reason: some View {
        Text(Self.reason(message))
            .font(Quiet.Fonts.label)
            .foregroundStyle(Quiet.ink2)
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("refusal-reason")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "xmark.circle.fill").foregroundStyle(Quiet.alarm)
                Text("Not taken").font(Quiet.Fonts.heading).foregroundStyle(Quiet.ink)
            }
            // A long reason scrolls; a short one sits under the heading.
            ViewThatFits(in: .vertical) {
                reason
                ScrollView { reason }
            }
            Spacer(minLength: 0)
            if message.offersSendAgain {
                Button {
                    dismiss()
                    model.resend(message)
                } label: {
                    Label("Send again", systemImage: "arrow.clockwise")
                        .font(Quiet.Fonts.label.weight(.semibold))
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("refusal-send-again")
            }
        }
        .padding(.horizontal, Quiet.Metrics.gutter)
        .padding(.top, 24)
        .padding(.bottom, 8)
        .presentationBackground(Quiet.paper)
    }
}

/// What became of a prompt Vendetta took: waiting for the agent, read,
/// dropped, which the owner may send again as a new message, or cancelled by
/// the owner before the agent had it.
struct ReceiptMark: View {
    @Environment(AppModel.self) private var model
    let message: Message
    let receipt: WireReceipt
    /// Send now was pressed: it waits for the router's answer.
    @State private var sentNow = false
    /// Cancel was pressed: it waits for the router's answer.
    @State private var cancelled = false

    var body: some View {
        switch receipt {
        case .waiting:
            HStack(spacing: 6) {
                mark("Waiting", "clock").accessibilityIdentifier("receipt-waiting")
                if model.canSendNow(message) {
                    Button {
                        sentNow = true
                        model.sendNow(message)
                    } label: {
                        Text("Send now")
                            .fixedSize()
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(sentNow ? AnyShapeStyle(.tertiary) : AnyShapeStyle(.tint))
                            .padding(.vertical, 6)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(sentNow)
                    .accessibilityHint("Stops the agent's turn so this message goes now")
                    .accessibilityIdentifier("receipt-send-now")
                }
                if model.canCancel(message) {
                    Button {
                        cancelled = true
                        model.cancelWaiting(message)
                    } label: {
                        Text("Cancel")
                            .fixedSize()
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(cancelled ? AnyShapeStyle(.tertiary) : AnyShapeStyle(.tint))
                            .padding(.vertical, 6)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(cancelled)
                    .accessibilityHint("Takes it back; it is never sent")
                    .accessibilityIdentifier("receipt-cancel")
                }
            }
            .task(id: message.id) {
                // Send now needs the chat's harness, which history names.
                if let topic = message.topic, model.isOnline, !model.history.contains(where: { $0.topic == topic }) {
                    await model.refreshHistory()
                }
            }
        case .read:
            mark("Read", "checkmark.circle.fill").accessibilityIdentifier("receipt-read")
        case .cancelled:
            mark("Cancelled", "xmark.circle").accessibilityIdentifier("receipt-cancelled")
        case .dropped:
            HStack(spacing: 6) {
                mark("Not delivered", "exclamationmark.circle.fill")
                    .foregroundStyle(Quiet.alarm)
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
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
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
        .font(Quiet.Fonts.kicker)
        .foregroundStyle(Quiet.muted)
        .lineLimit(1)
    }

    static func symbol(_ kind: WireOriginKind) -> String {
        switch kind {
        case .worker: "person.2.fill"
        case .agent: "apple.terminal"
        case .schedule: "calendar.badge.clock"
        case .dictation: "mic.fill"
        case .person: "person.fill"
        case .plugin: "puzzlepiece.extension.fill"
        case .process: "gearshape.fill"
        }
    }
}

/// A note between the people of a shared chat: who wrote it to whom, and
/// its text. Not the owner's bubble nor the agent's reply, with no delivery
/// marks, receipt, or Resend; one that names this person is marked on its edge.
struct NoteCard: View {
    let message: Message
    let note: WireNote

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(note.heading, systemImage: "person.2.fill")
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(Quiet.muted)
                .lineLimit(2)
                .accessibilityIdentifier("note-heading")
            MessageContent(message: message, active: false)
                .foregroundStyle(Quiet.ink)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 13)
        .padding(.vertical, 10)
        .frame(maxWidth: 520, alignment: .leading)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .overlay(alignment: .leading) {
            if message.mentionsMe {
                // Written to this person: a quiet mark down its edge.
                RoundedRectangle(cornerRadius: 1).fill(Color.app).frame(width: 2).padding(.vertical, 8)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(note.heading): \(message.text)")
        .accessibilityIdentifier("note-\(message.id)")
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
            Rectangle().fill(Quiet.rule2).frame(width: 1)
            Text(message.preview.isEmpty ? "Message" : message.preview)
                .font(.caption)
                .foregroundStyle(Quiet.muted)
                .lineLimit(2)
        }
        .padding(.horizontal, 2)
        .padding(.vertical, 2)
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
    /// The message's own photo an `@Photo N` chip opened.
    @State private var viewingPhoto: GalleryStart?
    @Environment(\.openReference) private var openReference
    @Environment(\.openPluginPage) private var openPluginPage

    var body: some View {
        content
            .environment(\.openPageLink, pageLinks)
            .fullScreenCover(item: $opening) { PageViewer(page: $0, topic: message.topic) }
            .fullScreenCover(item: $viewingPhoto) { start in
                MediaViewer(
                    items: message.blobs.filter(\.isMedia).map { MediaItem(blob: $0, message: message.id, topic: message.topic) },
                    start: start.id)
            }
    }

    /// Its links to the pages it carries open them in the app, as the server's
    /// `?page=` links and the pages' `file://` paths name them; its reference
    /// links open the chat and reply they name, with the chats its `refs` say.
    private var pageLinks: (@MainActor (URL) -> Bool)? {
        let pages = message.blobs.filter(\.isPage)
        let reference = openReference
        let photos = message.mentions?.contains { $0.kind == .photo } == true ? message.blobs : []
        let pluginPage = openPluginPage
        guard !pages.isEmpty || reference != nil || !photos.isEmpty || pluginPage != nil else { return nil }
        let open = $opening
        let viewing = $viewingPhoto
        let refs = message.refs
        return { url in
            if let link = PageMarks.link(url), let pluginPage {
                // `vendetta://page/PLUGIN/PAGE`: that plugin's page, such as a change.
                pluginPage(link.plugin, link.page)
                return true
            }
            if let number = Mention.photoNumber(url) {
                // `@Photo N` is the message's Nth attachment.
                guard photos.indices.contains(number - 1), photos[number - 1].isMedia else { return true }
                viewing.wrappedValue = GalleryStart(id: photos[number - 1].id)
                return true
            }
            if let target = Reference(url), let reference {
                reference(target, refs)
                return true
            }
            guard let blob = PageLink.page(url, in: pages) else { return false }
            open.wrappedValue = PageRef(blob)
            return true
        }
    }

    /// Its text with links; each agent or task an owner message names opens
    /// that chat or task.
    private func linked(_ text: String) -> AttributedString {
        guard let mentions = message.mentions, !mentions.isEmpty else { return Linkify.plain(text) }
        return Linkify.mentioned(text, mentions)
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 8) {
            messageBody
            // The owner's files on their way up, in pieces.
            if message.delivery == .sending, let client = message.clientId,
                message.blobs.contains(where: { $0.id.hasPrefix("local-") })
            {
                UploadBar(message: message, client: client)
            }
        }
    }

    @ViewBuilder
    private var messageBody: some View {
        switch message.kind {
        case .image, .video, .album:
            ImageGrid(blobs: message.blobs, message: message)
            if !message.text.isEmpty { RichText(linked(message.text)) }
        case .audio:
            // An agent's audio file: its name titles it, the link's text under it.
            if let blob = message.blobs.first { AudioFileRow(blob: blob, label: message.text, message: message) }
        case .speech, .voice:
            if let blob = message.blobs.first { AudioBubble(blob: blob, owner: message.from == .owner) }
            if let transcript = message.transcript, !transcript.isEmpty {
                VoiceTranscript(text: transcript, collapsed: collapsed, toggle: toggle)
            }
            if !message.text.isEmpty { RichText(linked(message.text)) }
        case .document:
            if let blob = message.blobs.first { DocumentBubble(blob: blob) }
            if !message.text.isEmpty { RichText(linked(message.text)) }
        case .text:
            text
            // A history copy of a reply carries its photos and videos.
            if !message.media.isEmpty { ImageGrid(blobs: message.media, message: message) }
            ForEach(message.blobs.filter(\.isAudioFile)) { blob in
                AudioFileRow(blob: blob, label: "", message: message)
            }
            // And its documents, each opening in Quick Look.
            ForEach(message.blobs.filter(\.isKeptDocument)) { blob in
                DocumentBubble(blob: blob)
            }
            if let marks = message.marks, !marks.isEmpty { MarkedReply(message: message, marks: marks) }
            if let marks = message.pageMarks, !marks.isEmpty { PageMarksReply(marks: marks) }
            // Interactive pages the agent linked travel with its reply.
            ForEach(message.blobs.filter { $0.mime == "text/html" }) { page in
                PageCard(blob: page, topic: message.topic)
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
                long { RichText(linked($0)) }
            }
        case .plain, .progressCard, .progressUpdate:
            long { RichText(linked($0)) }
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
                    StateGlyph(state: .running, size: 8)
                    Text("Working")
                } else {
                    Text("Activity")
                }
            }
            .font(Quiet.Fonts.kicker)
            .foregroundStyle(Quiet.muted)
            if !message.text.isEmpty {
                MarkdownView(
                    text: message.text, dimQuotes: true, limit: MessageContent.progressExcerpt, tail: true,
                    collapsed: collapsed, toggle: toggle)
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
                    case .plain, .question, .progressCard, .progressUpdate:
                        RichText(Linkify.plain(message.text))
                    }
                }
                .textSelection(.enabled)
                .environment(\.selectableText, true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding()
            }
            .navigationTitle(message.format == .progress ? "Activity" : "Message")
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
        VStack(alignment: .leading, spacing: 4) {
            // Thinking keeps its purple, as before the quiet look: its label, icon, and rule.
            Label("Thinking", systemImage: "brain")
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(Quiet.thinking)
            Text(RenderedMarkdown.inline(text))
                .font(.callout)
                .foregroundStyle(Quiet.muted)
                .lineLimit(open ? nil : 3)
        }
        .turnRule(Quiet.thinking, width: 2)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, 2)
        // A tap anywhere on it opens or closes it.
        .contentShape(Rectangle())
        .onTapGesture {
            scroll?.holdPlace()
            withAnimation(.quietMotion) { open.toggle() }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAction(named: open ? "Collapse" : "Expand") {
            scroll?.holdPlace()
            open.toggle()
        }
    }
}

extension View {
    /// A turn's working lines: thinking, tool calls, and what it said on the
    /// way, under a one-point rule at the leading edge, in a quieter ink.
    /// Thinking draws its own rule, in its purple.
    func turnRule(_ rule: Color = Quiet.rule2, width: CGFloat = 1) -> some View {
        padding(.leading, 12)
            .padding(.vertical, 2)
            .overlay(alignment: .leading) { Rectangle().fill(rule).frame(width: width) }
            .environment(\.messageInk, MessageInk(text: Quiet.ink2UI))
            .foregroundStyle(Quiet.ink2)
            .frame(maxWidth: 680, alignment: .leading)
    }
}

/// How far a message's files have uploaded, with a control that stops it:
/// the message then waits as failed, to send again from where it stopped.
struct UploadBar: View {
    @Environment(AppModel.self) private var model
    let message: Message
    let client: String

    var body: some View {
        if let progress = model.uploadProgress[client] {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Uploading \(Int((progress * 100).rounded(.down)))%")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(Quiet.muted)
                    ProgressView(value: progress)
                        .progressViewStyle(.linear)
                        .tint(Color.app)
                }
                Button {
                    model.cancelUpload(message)
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Quiet.ink2)
                        .frame(width: 24, height: 24)
                        .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: 6))
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Stop uploading")
                .accessibilityIdentifier("upload-cancel")
            }
            .frame(maxWidth: ImageGrid.width)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("upload-progress")
        }
    }
}
