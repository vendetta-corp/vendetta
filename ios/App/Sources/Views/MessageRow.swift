import VendettaKit
import SwiftUI
import UIKit

struct MessageRow: View, Equatable {
    @Environment(AppModel.self) private var model
    @Environment(\.hidesToolCalls) private var hidesToolCalls
    let message: Message
    /// How it draws, as the kit decides it once its chat changes.
    var look: MessageLook
    var latest: Bool
    var running: Bool
    /// None in a chat to read only.
    var reply: ((Message) -> Void)?
    var open: (Message) -> Void
    var toggle: (() -> Void)? = nil
    /// A resolved question menu's thread: the pages of its question, shown as one.
    var thread: QuestionThread? = nil
    /// Its text collapsed, as the chat passes it: read here, every row of a long
    /// chat would redraw when any one collapses. Nil reads it from the model.
    var collapsed: Bool? = nil
    /// The chat's share, in another person's chat: approvals stay the sharer's.
    var shared: WireSharedFrom? = nil
    /// Its chat is read-only, its worker out of reach: no answers to questions or approvals.
    var readOnly = false
    /// Read aloud now, as the chat passes it: read here, every row would redraw as
    /// the speaker moves on. Nil reads it from the model.
    var speaking: Bool? = nil

    /// Asking before it goes again, and what that says: its mark holds the dialog.
    @State private var asking: String?

    /// Whether its question's or approval's buttons show.
    private var buttons: Bool { !readOnly && look.showsButtons(shared: shared) }

    /// The owner's own message; one sent in their place shows as its sender's card.
    var owner: Bool { message.isOwn }

    /// A row redraws when what it shows changes, not whenever its chat does;
    /// its actions belong to the chat and change nothing it shows.
    nonisolated static func == (lhs: MessageRow, rhs: MessageRow) -> Bool {
        lhs.message == rhs.message && lhs.look == rhs.look && lhs.latest == rhs.latest
            && lhs.running == rhs.running
            && (lhs.toggle == nil) == (rhs.toggle == nil) && lhs.thread == rhs.thread
            && lhs.collapsed == rhs.collapsed && lhs.shared == rhs.shared && lhs.readOnly == rhs.readOnly
            && lhs.speaking == rhs.speaking
    }

    /// Question menus render as their own card, without a text bubble.
    private var cardOnly: Bool { message.format == .question && QuestionCard(message: message) != nil }

    /// Shown as a card whose text says the same: an answer receipt, or a
    /// question that takes no more answers.
    private var answerCard: Bool { look.kind == .answered || look.kind == .resolved }

    var body: some View {
        HStack(alignment: .bottom, spacing: 0) {
            VStack(alignment: .leading, spacing: 4) {
                if let writer = look.writer, look.kind != .origin { WriterLine(writer: writer) }
                if owner, let page = message.page {
                    PageOrigin(title: page)
                }
                if let quote = look.quote {
                    ReplyQuote(text: quote, from: look.quoteFrom)
                } else if let item = message.progressItem {
                    ProgressItemQuote(text: item.text)
                }
                switch look.kind {
                case .note: if let note = message.note { NoteCard(message: message, note: note, sizes: look.sizes) }
                case .origin:
                    if let origin = message.origin {
                        OriginCard(message: message, origin: origin.of(look.writer), sizes: look.sizes, toggle: toggle ?? { model.toggleCollapsed(message.id) })
                    }
                case .thinking: ThinkingNote(text: message.text)
                case .timer: if let timer = message.timer { TimerCard(message: message, timer: timer) }
                case .alert: AlertBubble(message: message)
                case .answered: if let answered = message.answered { AnsweredCard(answered: answered, thread: thread, receipt: look.receipt) }
                case .resolved:
                    ResolvedQuestionView(
                        thread: thread
                            ?? QuestionThread(
                                menus: [message], ending: .resolved, titles: look.asked.map { [$0] } ?? [], note: look.askedNote))
                case .progressCard: if let progress = message.progress { ProgressCard(message: message, progress: progress) }
                case .progressUpdate: if let update = message.progressUpdate { ProgressUpdateLine(update: update) }
                case .secret: if let secret = message.secret { SecretCardView(card: secret, message: message, answers: !readOnly) }
                case .approval:
                    if let card = look.approval {
                        ApprovalCardView(card: card, message: message, buttons: buttons)
                    }
                case .bubble: if !cardOnly { bubble.fixedSize(horizontal: false, vertical: true) }
                }
                ForEach(look.marks, id: \.self) { mark in
                    Text(mark).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if !message.buttons.isEmpty && message.approval == nil && message.secret == nil {
                    if let card = QuestionCard(message: message) {
                        QuestionCardView(card: card, message: message, reply: reply ?? { _ in }, buttons: buttons, note: look.askedNote)
                    } else if !readOnly {
                        ChoiceButtons(message: message)
                    }
                }
                if let reply, message.replyPrompt, !readOnly {
                    Button {
                        reply(message)
                    } label: {
                        Label("Reply", systemImage: "arrowshape.turn.up.left")
                    }
                    .buttonStyle(ChatButtonStyle(fills: false))
                    .accessibilityIdentifier("reply-prompt")
                }
                // A prompt that needs the owner, or that the owner took back, shows its mark wherever it is in a run.
                if look.footer { footer }
            }
            if !owner {
                // Beside the message being read aloud: a spinner while its
                // voice is prepared, then a live waveform.
                if speaking ?? model.speaker.isSpeaking(message.id) {
                    Group {
                        if model.speaker.loading {
                            ProgressView().controlSize(.small)
                        } else {
                            Image(systemName: "waveform")
                                .foregroundStyle(Quiet.mine)
                                .symbolEffect(.variableColor.iterative, isActive: !model.speaker.paused)
                        }
                    }
                    .padding(.leading, 6)
                    .padding(.bottom, look.last ? 22 : 6)
                    .transition(.scale.combined(with: .opacity))
                    .accessibilityLabel(model.speaker.loading ? "Preparing to read aloud" : "Reading aloud")
                }
            }
            // Whoever wrote it, it starts at the chat's edge, however narrow it is.
            Spacer(minLength: 0)
        }
        .contextMenu {
            if !message.writing {
            // A note is between people: the agent never saw it, so nothing replies to it.
            if let reply, message.note == nil {
                Button { reply(message) } label: { Label("Reply", systemImage: "arrowshape.turn.up.left") }
            }
            // The menu is built with the row, so it must not derive the spoken text.
            if message.mayBeSpoken {
                Button {
                    let text = model.state.spokenText(message, toolCalls: !hidesToolCalls)
                    if !model.speaker.speak(message, text: text, server: model.state.narrationText(message)) { model.toast = .init(text: "Nothing to read aloud") }
                } label: {
                    Label("Listen", systemImage: "speaker.wave.2")
                }
            }
            if !message.text.isEmpty {
                if !answerCard {
                    Button { open(message) } label: { Label("Open in reader", systemImage: "doc.text.magnifyingglass") }
                }
                Button { UIPasteboard.general.string = message.text } label: { Label("Copy", systemImage: "doc.on.doc") }
                // Holding a link opens this menu, so its links can be copied here.
                let links = message.webLinks
                if links.count == 1, let link = links.first {
                    Button { UIPasteboard.general.url = link } label: { Label("Copy link", systemImage: "link") }
                } else if links.count > 1 {
                    Menu {
                        ForEach(links, id: \.self) { link in
                            Button(link.absoluteString) { UIPasteboard.general.url = link }
                        }
                    } label: {
                        Label("Copy link", systemImage: "link")
                    }
                }
                ShareLink(item: message.text) { Label("Share", systemImage: "square.and.arrow.up") }
            }
            if message.receipt == .dropped, model.canResend(message) {
                Button { model.resendDropped(message) } label: { Label("Resend", systemImage: "arrow.clockwise") }
            }
            if message.isHeld {
                Button(role: .destructive) { model.cancelWaiting(message) } label: { Label("Cancel", systemImage: "xmark") }
            }
            if message.offersSendAgain {
                Button {
                    if model.mayRunTwice(message) { asking = model.sendAgainNote(message) } else { model.resend(message) }
                } label: {
                    Label("Send again", systemImage: "arrow.clockwise")
                }
            }
            if message.delivery == .failed {
                Button(role: .destructive) { model.discard(message) } label: { Label("Discard", systemImage: "trash") }
            }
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
            cut: look.collapse, short: look.short, sizes: look.sizes, toggle: toggle ?? { model.toggleCollapsed(message.id) })
        if message.kind == .image || message.kind == .video || message.kind == .album, message.text.isEmpty, message.blobs.allSatisfy(\.isMedia) {
            // Photos and videos alone are a card themselves.
            content
        } else if owner {
            // What the owner wrote: a card in their blue, the width of the chat, on every project.
            content
                .foregroundStyle(Quiet.ink)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .frame(maxWidth: 680, alignment: .leading)
                .chatCard(Quiet.owner, edge: Quiet.ownerEdge)
        } else {
            // What the agent says sits on the page at reading width, in full ink.
            content
                .foregroundStyle(Quiet.ink)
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
            if look.edited {
                Text("edited")
            }
            Text(message.date, format: .dateTime.hour().minute())
            if owner { DeliveryMark(message: message, asking: $asking) }
        }
        .font(Quiet.Fonts.time)
        .monospacedDigit()
        .foregroundStyle(Quiet.muted)
    }
}

extension Message {
    /// Whether what it asks takes an answer here, on buttons `ChatAnswers` holds.
    func takesAnswer(_ look: MessageLook, shared: WireSharedFrom?, readOnly: Bool) -> Bool {
        guard !readOnly, !buttons.isEmpty else { return false }
        return secret.map { $0.decision == nil } ?? look.showsButtons(shared: shared)
    }

    /// It says something in words; an audio file's stand under its name.
    var speaks: Bool {
        kind != .audio && (!text.isEmpty || transcript?.isEmpty == false || parts?.isEmpty == false || edits?.isEmpty == false)
    }

    /// Something came with its words: a photo, a player, a file, or marks drawn on one.
    var carries: Bool { !blobs.isEmpty || marks?.isEmpty == false || pageMarks?.isEmpty == false }
}

struct DeliveryMark: View {
    @Environment(AppModel.self) private var model
    let message: Message
    /// What it says as it asks before sending again one Vendetta may already have.
    @Binding var asking: String?

    var body: some View {
        // Once Vendetta took it, what the agent did with it says more.
        if let receipt = message.receipt, message.isHeld || [.queued, .delivered, .accepted].contains(message.delivery) {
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
            Image(systemName: "checkmark.circle").foregroundStyle(Quiet.liveInk).accessibilityLabel("Accepted")
        case .rejected:
            RefusalMark(message: message)
        case .failed where message.refusal != nil:
            // Refused for its sandbox before anything reached it: the
            // worker's sentence, never a resend.
            Label(message.error ?? "Not sent", systemImage: "exclamationmark.circle")
                .foregroundStyle(Quiet.alarmInk)
                .accessibilityIdentifier("delivery-refused")
        case .failed:
            // One Vendetta may already have, here or on another server.
            let asks = message.error == ChatState.unconfirmed || model.mayRunTwice(message)
            Button {
                if asks { asking = model.sendAgainNote(message) } else { model.resend(message) }
            } label: {
                Label(message.error ?? "Not sent", systemImage: "exclamationmark.circle")
                    .foregroundStyle(Quiet.alarmInk)
            }
            .buttonStyle(.plain)
            .accessibilityHint(asks ? "Asks to send it again or discard it" : "Sends it again")
            .accessibilityIdentifier("delivery-failed")
            .confirmationDialog(
                "Send this again?", isPresented: Binding(get: { asking != nil }, set: { if !$0 { asking = nil } }),
                titleVisibility: .visible, presenting: asking
            ) { _ in
                Button("Send again") { model.resend(message) }
                Button("Discard", role: .destructive) { model.discard(message) }
            } message: { note in
                Text(note)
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
            Image(systemName: "xmark.circle")
                .foregroundStyle(Quiet.alarmInk)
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
            .secondFont()
            .foregroundStyle(Quiet.ink2)
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("refusal-reason")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "xmark.circle").foregroundStyle(Quiet.alarmInk)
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
                }
                .buttonStyle(ChatButtonStyle(primary: true))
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

    var body: some View {
        switch receipt {
        case .waiting:
            // Send now and Cancel are on the queued card above the composer, as is why one waits on this iPhone.
            mark(message.isHeld ? "Not sent yet" : message.reason ?? "Queued", "clock").accessibilityIdentifier("receipt-waiting")
            .task(id: message.id) {
                // Send now needs the chat's harness, which history names.
                if let topic = message.topic, model.isOnline, !model.history.contains(where: { $0.topic == topic }) {
                    await model.refreshHistory()
                }
            }
        case .read:
            mark("Read", "checkmark.circle").accessibilityIdentifier("receipt-read")
        case .cancelled:
            mark("Cancelled", "xmark.circle").accessibilityIdentifier("receipt-cancelled")
        case .dropped:
            HStack(spacing: 6) {
                mark("Not delivered", "exclamationmark.circle")
                    .foregroundStyle(Quiet.alarmInk)
                    .accessibilityIdentifier("receipt-dropped")
                let enabled = model.canResend(message)
                Button { model.resendDropped(message) } label: {
                    Text("Resend")
                        .fixedSize()
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(enabled ? Quiet.mine : Quiet.faint)
                        .padding(.vertical, 6)
                        .tapArea(above: 7, below: 7, sides: 6)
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

extension WireOrigin {
    /// In a group, by the name it has for who wrote it.
    func of(_ writer: Writer?) -> WireOrigin {
        guard let writer else { return self }
        return WireOrigin(kind: kind, name: writer.name, topic: topic, via: via)
    }
}

/// A prompt someone else sent in the owner's place: a card labeled with its
/// sender, whose name opens the sender's chat, its words about four lines tall
/// until opened. No delivery marks, receipts, or Resend: it is not the owner's.
struct OriginCard: View {
    @Environment(AppModel.self) private var model
    let message: Message
    let origin: WireOrigin
    /// Its files' sizes (`MessageLook.sizes`).
    var sizes: [String: String] = [:]
    var toggle: () -> Void
    /// The words' height laid out whole.
    @State private var full: CGFloat = 0
    @ScaledMetric(relativeTo: .body) private var clamp: CGFloat = 92

    var body: some View {
        // Cards start closed, so the collapsed list records those opened.
        let open = model.isCollapsed(message.id)
        // Until laid out, a long text is taken to need clamping, so the card does not jump.
        let long = message.speaks && (full > 0 ? full > clamp + 4 : (message.transcript ?? message.text).count > 220)
        let clamped = !open && long
        VStack(alignment: .leading, spacing: 6) {
            label
            // What came with the words is whole, folded or not.
            if message.carries, message.kind != .text { MessageContent(message: message, active: false, sizes: sizes, part: .carried) }
            if clamped {
                // Its first lines: a still scroll view starts at the top, however
                // tall the text is, and its links still take taps.
                ScrollView(.vertical) { words.frame(maxWidth: .infinity, alignment: .leading) }
                    // The chat's own scroll view keeps to its end; this one starts at the top.
                    .defaultScrollAnchor(.top)
                    .scrollDisabled(true)
                    .frame(height: clamp)
                    .mask {
                        LinearGradient(
                            stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.62), .init(color: .clear, location: 1)],
                            startPoint: .top, endPoint: .bottom)
                    }
            } else if message.speaks {
                words
            }
            if long {
                MoreButton(title: open ? "Show less" : "Show more", expand: !open, action: toggle)
            }
            if message.carries, message.kind == .text { MessageContent(message: message, active: false, sizes: sizes, part: .carried) }
        }
        .padding(.horizontal, 13)
        .padding(.vertical, 10)
        .chatCard()
        .accessibilityElement(children: .contain)
        .accessibilityLabel(origin.title)
        .accessibilityIdentifier("origin-\(message.id)")
    }

    /// The words laid out whole, measured.
    private var words: some View {
        MessageContent(message: message, active: false, part: .words)
            .fixedSize(horizontal: false, vertical: true)
            // The tallest seen for this text: a clipped layout may report the clip.
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { full = max(full, $0) }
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
                        Text(name).fontWeight(.semibold).foregroundStyle(Quiet.mine)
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
    /// Its files' sizes (`MessageLook.sizes`).
    var sizes: [String: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(note.heading, systemImage: "person.2.fill")
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(Quiet.muted)
                .lineLimit(2)
                .accessibilityIdentifier("note-heading")
            MessageContent(message: message, active: false, sizes: sizes)
                .foregroundStyle(Quiet.ink)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 13)
        .padding(.vertical, 10)
        .frame(maxWidth: 520, alignment: .leading)
        .chatCard()
        .overlay(alignment: .leading) {
            if message.mentionsMe {
                // Written to this person: a quiet mark down its edge.
                RoundedRectangle(cornerRadius: 1).fill(Quiet.mine).frame(width: 2).padding(.vertical, 8)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(note.heading): \(message.text)")
        .accessibilityIdentifier("note-\(message.id)")
    }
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
        .font(.footnote)
        .foregroundStyle(Quiet.ink2)
        .accessibilityLabel("Sent from the page \(title)")
        .accessibilityIdentifier("page-origin")
    }
}

struct ReplyQuote: View {
    /// The quoted message's preview, as the kit works it out, and who wrote it.
    let text: String
    var from: String? = nil

    private var line: AttributedString {
        guard let from else { return AttributedString(text) }
        var name = AttributedString(from + " ")
        name.font = .footnote.weight(.semibold)
        return name + AttributedString(text)
    }

    var body: some View {
        HStack(spacing: 10) {
            RoundedRectangle(cornerRadius: 1).fill(Quiet.rule2).frame(width: 2)
            Text(line)
                .font(.footnote)
                .foregroundStyle(Quiet.ink2)
                .lineLimit(2)
        }
        .padding(.vertical, 2)
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct MessageContent: View {
    let message: Message
    var active: Bool
    var collapsed = false
    /// Where its Markdown cuts collapsed, and its other text as it shows
    /// collapsed, when it is long enough to collapse (`MessageLook`).
    var cut: Collapse? = nil
    var short: String? = nil
    /// Its files' sizes, by blob, as its look words them (`MessageLook.sizes`).
    var sizes: [String: String] = [:]
    /// Its words, or what came with them, where a card folds the words alone.
    enum Part { case whole, words, carried }
    var part = Part.whole
    /// Nil where a message cannot collapse, such as the reader and sheets.
    var toggle: (() -> Void)?
    /// A page one of its links names, open full screen.
    @State private var opening: PageRef?
    /// The message's own photo an `@Photo N` chip opened.
    @State private var viewingPhoto: GalleryStart?
    @Environment(AppModel.self) private var model: AppModel?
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
    /// `?page=` links and the pages' `file://` paths name them, and so do the
    /// server's links to other pages; its reference links open the chat and reply
    /// they name, with the chats its `refs` say.
    private var pageLinks: (@MainActor (URL) -> Bool)? {
        let pages = message.blobs.filter(\.isPage)
        let reference = openReference
        let photos = message.mentions?.contains { $0.kind == .photo } == true ? message.blobs : []
        let pluginPage = openPluginPage
        guard !pages.isEmpty || reference != nil || !photos.isEmpty || pluginPage != nil else { return nil }
        let open = $opening
        let viewing = $viewingPhoto
        let refs = message.refs
        let app = model
        let topic = message.topic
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
            if let blob = app?.carriedPage(url, in: pages) {
                open.wrappedValue = PageRef(blob)
                return true
            }
            // The server's own link to a page the message does not carry: asked for by name.
            return app?.openOwnPage(url, from: topic) == true
        }
    }

    /// Its text with links; each agent or task an owner message names opens
    /// that chat or task.
    private func linked(_ text: String) -> AttributedString {
        guard let mentions = message.mentions, !mentions.isEmpty else { return Linkify.plain(text) }
        return Linkify.mentioned(text, mentions)
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: ChatBubble.gap) {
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
        switch part {
        case .words: words
        case .carried: carried
        case .whole:
            if message.kind == .text {
                words
                carried
            } else {
                carried
                words
            }
        }
    }

    @ViewBuilder
    private var words: some View {
        switch message.kind {
        // Its name titles an agent's audio file, the link's text under it (`carried`).
        case .audio: EmptyView()
        case .image, .video, .album, .speech, .voice, .document:
            if let transcript = message.transcript, !transcript.isEmpty {
                VoiceTranscript(text: transcript, short: short, collapsed: collapsed, toggle: toggle)
            }
            if !message.text.isEmpty { RichText(linked(message.text)) }
        case .text:
            if let parts = message.parts, parts.contains(where: { $0.kind != .text }) {
                // Tool lines and edit cards where the agent made them.
                MessageParts(message: message, parts: parts, cut: cut, collapsed: collapsed, toggle: toggle)
            } else {
                text
                if let edits = message.edits, !edits.isEmpty { LiveEditCards(edits: edits, link: message.editsLink) }
            }
        }
    }

    @ViewBuilder
    private var carried: some View {
        switch message.kind {
        case .image, .video: ImageGrid(blobs: message.blobs, message: message)
        case .album:
            if !message.media.isEmpty { ImageGrid(blobs: message.blobs, message: message) }
            // Files have no picture: each stands under the photos, or alone.
            ForEach(Array(message.blobs.filter { !$0.isMedia }.enumerated()), id: \.offset) { _, blob in
                DocumentBubble(blob: blob, size: sizes[blob.id])
            }
        case .audio: if let blob = message.blobs.first { AudioFileRow(blob: blob, label: message.text, message: message) }
        case .speech, .voice: if let blob = message.blobs.first { AudioBubble(blob: blob, owner: message.from == .owner) }
        case .document: if let blob = message.blobs.first { DocumentBubble(blob: blob, size: sizes[blob.id]) }
        case .text:
            // A history copy of a reply carries its photos and videos.
            if !message.media.isEmpty { ImageGrid(blobs: message.media, message: message) }
            ForEach(message.blobs.filter(\.isAudioFile)) { blob in
                AudioFileRow(blob: blob, label: "", message: message)
            }
            // And its documents, each opening in Quick Look.
            ForEach(message.blobs.filter(\.isKeptDocument)) { blob in
                DocumentBubble(blob: blob, size: sizes[blob.id])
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
            MarkdownView(text: message.text, cut: cut, collapsed: collapsed, toggle: toggle)
        case .progress:
            ProgressContent(message: message, active: active, collapsed: collapsed, cut: cut, toggle: toggle)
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
        if let toggle, let short {
            VStack(alignment: .leading, spacing: 8) {
                content(collapsed ? short : message.text)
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
    /// As it shows collapsed, when it is long enough to collapse.
    var short: String?
    var collapsed: Bool
    var toggle: (() -> Void)?

    var body: some View {
        let long = toggle != nil && short != nil
        VStack(alignment: .leading, spacing: 4) {
            Text(long && collapsed ? short ?? text : text)
                .font(.callout)
                .foregroundStyle(Quiet.ink)
                .fixedSize(horizontal: false, vertical: true)
            if long {
                MoreButton(title: collapsed ? "Show more" : "Show less", expand: collapsed, action: toggle)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityLabel("Transcription: \(text)")
    }
}

/// Bold ranges are UTF-16 offsets, exactly as the server counts them.
func styled(_ text: String, bold: [[Int]]) -> AttributedString {
    let value = NSMutableAttributedString(string: text)
    let length = (text as NSString).length
    for range in bold where range.count == 2 && range[0] < range[1] && range[1] <= length {
        value.addAttribute(
            .font, value: UIFont.preferredFont(forTextStyle: .callout).withTraits(.traitBold),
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
    var cut: Collapse? = nil
    var toggle: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                if active {
                    StateGlyph(state: .running, size: 14)
                    Text("Working")
                } else {
                    Text("Activity")
                }
            }
            .font(Quiet.Fonts.kicker)
            .foregroundStyle(Quiet.muted)
            if !message.text.isEmpty {
                MarkdownView(
                    text: message.text, cut: cut, collapsed: collapsed, toggle: toggle)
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
                        MarkdownView(text: message.text)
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
        ChatAnswers(request: message.id) { rows }
            .frame(maxWidth: 360)
            .onChange(of: message.buttons) { _, _ in pressed = nil }
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(message.buttons.enumerated()), id: \.offset) { _, row in
                HStack(spacing: 6) {
                    ForEach(row, id: \.self) { button in
                        let role = ChoiceRole(button)
                        Button(role: role == .destructive ? .destructive : role == .cancel ? .cancel : nil) {
                            pressed = button.data
                            model.press(button, on: message)
                        } label: {
                            Text(button.text)
                        }
                        .buttonStyle(ChatButtonStyle(dimmed: pressed != nil))
                        .disabled(pressed != nil)
                        .accessibilityIdentifier("choice-\(button.text)")
                    }
                }
            }
        }
    }
}

/// The agent's thinking in the second grey under its own mark, folded to a
/// few lines until tapped, so it never reads as a reply.
struct ThinkingNote: View {
    let text: String
    @State private var open = false
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var rowID

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                KindIcon(symbol: ToolIcon.thinking, color: Quiet.thinking)
                Text("Thinking").secondFont().foregroundStyle(Quiet.ink2)
            }
            RichText(RenderedMarkdown.inline(text), font: TextFont(style: .subheadline), secondary: true)
                .lineLimit(open ? nil : 3)
        }
        .frame(maxWidth: 680, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        // A tap anywhere on it opens or closes it.
        .contentShape(Rectangle())
        .onTapGesture {
            scroll?.holdPlace(in: rowID, opens: !open)
            withAnimation(.quietMotion) { open.toggle() }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAction(named: open ? "Collapse" : "Expand") {
            scroll?.holdPlace(in: rowID, opens: !open)
            open.toggle()
        }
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
                        .tint(Quiet.mine)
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
