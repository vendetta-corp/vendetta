import VendettaKit
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

struct Composer: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    @Binding var replyTo: Message?
    /// A Progress item replied to instead, as the strip and cards offer.
    @Binding var replyItem: ProgressReply?
    @State private var text = ""
    /// Saves the draft once typing pauses: every chat row shows drafts, so a
    /// save per keystroke would redraw them all.
    @State private var drafting: Task<Void, Never>?
    @State private var attachments: [OutgoingAttachment] = []
    static let expandWidth: CGFloat = 32
    /// The text takes more than one line: the expand button shows.
    @State private var multiline = false
    @State private var expanded = false
    @State private var recorder = VoiceRecorder()
    @State private var cancelRecording = false
    /// How far the held voice button has slid left; the bar's cancel hint follows it.
    @State private var recordingSlide: CGFloat = 0
    /// Agents and tasks picked with @, referenced when the message goes.
    @State private var mentioned: [Mention] = []
    /// Who else sees a shared chat was asked for since it opened.
    @State private var askedPeople = false
    @State private var focused = false
    /// The attached photo open in the editor.
    @State private var editing: EditingPhoto?
    /// The agent's turn runs: Stop ends it, and Queue keeps what is typed for after it.
    var running = false
    /// The agent is starting: what is typed goes to the chat's queue, which
    /// goes on after its first turn; photos, files, and voice wait until it is ready.
    var queues = false
    /// The modes row shows above the field unless the working line carries it.
    var showsModes = true
    /// A rule above it, unless the working line sits on it as part of it.
    var ruled = true

    /// Something is typed or attached: Send shows, enabled once it can go.
    private var drafted: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty
    }

    private var canSend: Bool {
        if let note {
            return note.blocked == nil && !model.notesSending.contains(topic ?? "")
        }
        if queues { return !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && attachments.isEmpty }
        // A video still preparing goes with the message, so it waits for it.
        return drafted && model.preparing == 0
    }

    /// Which of Stop, Queue, Send, and the voice button show now.
    private var buttons: ComposerButtons {
        ComposerButtons(
            recording: recorder.active, running: running && topic != nil, drafted: drafted, canSend: canSend,
            attached: !attachments.isEmpty, simple: model.simple, note: note != nil, queues: queues,
            transcription: model.listing.transcription)
    }

    /// The draft names a person of this shared chat: it goes to them as a note.
    private var note: NoteDraft? {
        model.noteDraft(topic: topic, text: text, attachments: attachments.count, replying: replying)
    }

    /// The message box quotes a message or a Progress item.
    private var replying: Bool { replyTo != nil || replyItem != nil }

    /// The chat's people, for the field's chips.
    private var peopleNames: [String] { model.people(of: topic).map(\.display_name) }

    var body: some View {
        VStack(spacing: 0) {
            if ruled { Hairline() }
            if let replyTo {
                HStack {
                    ReplyQuote(message: replyTo)
                    Spacer()
                    Button {
                        self.replyTo = nil
                    } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                    }
                    .accessibilityLabel("Cancel reply")
                }
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            } else if let replyItem {
                HStack {
                    ProgressItemQuote(text: replyItem.text)
                    Spacer()
                    Button {
                        self.replyItem = nil
                    } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                    }
                    .accessibilityLabel("Cancel reply")
                    .accessibilityIdentifier("cancel-progress-reply")
                }
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            if !attachments.isEmpty || model.preparing > 0 {
                AttachmentTray(attachments: $attachments, edit: { editing = EditingPhoto(index: $0) }, removed: removed)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            // Commands do not go as replies, so none are offered while replying.
            if let topic, let query = focused && !recorder.active && !replying ? SlashCommand.typing(in: text) : nil,
               CommandPicker.shows(model.slashCommands(topic: topic), query) {
                CommandPicker(topic: topic, query: query) { command in
                    Haptics.select()
                    text = command.inserted
                }
                .transition(.move(edge: .bottom).combined(with: .opacity))
            } else if let term = focused && !recorder.active ? Mention.typing(in: text) : nil {
                MentionPicker(topic: topic, term: term, photos: photos) { mention in
                    Haptics.select()
                    text = mention.inserted(into: text)
                    // Photos are named by their place, read again as the message
                    // goes; people by the text, as a note.
                    if mention.kind == .agent || mention.kind == .task { mentioned.append(mention) }
                }
                .onAppear(perform: askPeople)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            } else if !recorder.active && showsModes {
                ComposerModes(topic: topic)
            }
            if let note, !recorder.active {
                NoteWarning(blocked: note.blocked)
                    .transition(.opacity)
            }
            // The voice button keeps its place while recording, so its gesture
            // survives the bar replacing the text field. Every button sits inside
            // the field's box, as in the web client.
            HStack(alignment: .bottom, spacing: 4) {
                if recorder.active {
                    RecordingBar(recorder: recorder, cancelling: cancelRecording, slide: recordingSlide, boxed: true) {
                        _ = recorder.finish(cancel: true)
                        Haptics.select()
                    }
                    .transition(.move(edge: .trailing).combined(with: .opacity))
                } else {
                    if !queues { AttachButton(attachments: $attachments) }
                    ComposerField(
                        text: $text, focused: $focused, placeholder: placeholder, chips: peopleNames,
                        multiline: { lines in withAnimation(.quietMotion) { multiline = lines } }, pasted: attach
                    )
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 12)
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("composer")
                }
                actionButtons
            }
            // A multi-line text leaves room above Send for the expand button.
            .frame(minHeight: multiline && !recorder.active ? Self.expandWidth + 44 : nil, alignment: .bottom)
            .padding(4)
            .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius))
            .overlay(
                RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius)
                    .strokeBorder(focused ? Quiet.muted : Quiet.rule2, lineWidth: Quiet.Metrics.hairline)
            )
            .overlay(alignment: .topTrailing) {
                // As Telegram's: in the box's top-right corner once the text
                // runs past a line, over the column Send sits at the foot of.
                if multiline && !recorder.active {
                    Button {
                        Haptics.select()
                        expanded = true
                    } label: {
                        Image(systemName: "arrow.up.left.and.arrow.down.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(Quiet.muted)
                            .frame(width: Self.expandWidth, height: Self.expandWidth)
                            .contentShape(Rectangle().inset(by: -6))
                    }
                    .buttonStyle(.plain)
                    .padding(4)
                    .accessibilityLabel("Expand")
                    .accessibilityHint("Writes in full screen")
                    .accessibilityIdentifier("expand-composer")
                    .transition(.opacity)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 4)
            .padding(.bottom, 12)
        }
        .background(Quiet.paper)
        .animation(.quietMotion, value: canSend)
        .animation(.quietMotion, value: running)
        .animation(.quietMotion, value: recorder.active)
        .animation(.quietMotion, value: replyTo?.id)
        .animation(.quietMotion, value: replyItem)
        .animation(.quietMotion, value: attachments.count)
        .animation(.quietMotion, value: note != nil)
        .onDisappear { _ = recorder.finish(cancel: true) }
        .fullScreenCover(isPresented: $expanded) {
            ExpandedComposer(
                text: $text, attachments: $attachments, placeholder: placeholder,
                title: topic.map { model.listing.displayName($0) } ?? "Vendetta", send: send,
                voice: model.listing.transcription && !queues ? { note in
                    model.send(text: "", topic: topic, replyTo: replyTo?.id, progressItem: replyItem, attachments: [note])
                    replyTo = nil
                    replyItem = nil
                } : nil
            )
            .environment(model)
        }
        .onChange(of: replyTo?.id) { _, id in if id != nil { focused = true } }
        .onChange(of: replyItem) { _, item in if item != nil { focused = true } }
        .onAppear {
            if text.isEmpty { text = model.draft(topic) }
            takeForward()
            if attachments.isEmpty { attachments = model.draftAttachments(topic) }
            // A kept draft may already name someone.
            if text.contains("@") { askPeople() }
        }
        // A chat opened before its state arrived learns only then that it is shared.
        .onChange(of: model.isSharedChat(topic)) { _, shared in
            if shared && text.contains("@") { askPeople() }
        }
        .onChange(of: model.draftForward?.id) { _, _ in takeForward() }
        .onChange(of: attachments) { _, attachments in model.setDraftAttachments(attachments, for: topic) }
        .editsPhotos($attachments, editing: $editing)
        .onChange(of: text) { _, text in
            drafting?.cancel()
            drafting = Task {
                try? await Task.sleep(nanoseconds: 400_000_000)
                if !Task.isCancelled { model.setDraft(text, for: topic) }
            }
        }
        .onDisappear {
            drafting?.cancel()
            model.setDraft(text, for: topic)
        }
    }

    /// A forward's draft for this chat, put in the field in place of what it held (it already follows that).
    private func takeForward() {
        guard let forward = model.draftForward, forward.topic == ChatState.key(topic) else { return }
        model.draftForward = nil
        drafting?.cancel()
        text = forward.text
        focused = true
    }

    @ViewBuilder
    private var actionButtons: some View {
        // While the turn runs and nothing is typed or attached: Stop, beside the voice button.
        // Once text is typed: Queue beside Send; with attachments, Send alone.
        let shown = buttons
        if shown.contains(.stop), let topic {
            Button { Task { await model.interrupt(topic: topic) } } label: {
                Image(systemName: "stop.fill")
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(Quiet.ink)
                    .frame(width: 44, height: 44)
                    .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                    .overlay(
                        RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius)
                            .strokeBorder(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .opacity(model.interrupting.contains(topic) ? 0.5 : 1)
            .disabled(model.interrupting.contains(topic))
            .accessibilityLabel("Stop")
            .accessibilityHint("Ends the agent's turn; it keeps running")
            .accessibilityIdentifier("stop-turn")
            .transition(.scale.combined(with: .opacity))
        }
        // While the turn runs with text typed: Queue for after it, beside Send, quieter than it.
        if shown.contains(.queue) {
            Button(action: enqueue) {
                Image(systemName: "text.badge.plus")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(Quiet.ink)
                    .frame(width: 44, height: 44)
                    .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                    .overlay(
                        RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius)
                            .strokeBorder(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Queue for After This Turn")
            .accessibilityHint("Sends it once the agent's turn ends")
            .accessibilityIdentifier("queue-turn")
            .transition(.scale.combined(with: .opacity))
        }
        // The voice button stays in one branch, so a recording's hold survives.
        if shown.contains(.send) {
            // Where Vendetta transcribes nothing, Send stands in for the voice button.
            Button(action: send) {
                Image(systemName: queues ? "text.badge.plus" : "arrow.up")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(canSend ? Color.onApp : Quiet.muted)
                    .frame(width: 44, height: 44)
                    .background(canSend ? Color.app : Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
            .accessibilityLabel(queues ? "Queue" : note == nil ? "Send" : "Send Note")
            .accessibilityHint(queues ? "Sends it once the agent is ready" : note == nil ? "" : "Only the people it names see it")
            .accessibilityIdentifier("send")
            .transition(.scale.combined(with: .opacity))
        } else if shown.contains(.voice) {
            voiceButton
        }
    }

    private var voiceButton: some View {
        VoiceButton(recorder: recorder, cancelling: $cancelRecording, slide: $recordingSlide, boxed: true) { note in
            model.send(text: "", topic: topic, replyTo: replyTo?.id, progressItem: replyItem, attachments: [note])
            replyTo = nil
            replyItem = nil
        }
        .transition(.scale.combined(with: .opacity))
    }

    private var placeholder: String {
        if replyTo?.replyPrompt == true || replyTo?.question != nil { return "Your answer" }
        if queues { return "Queue a message" }
        return topic == nil ? "Message Vendetta" : "Message"
    }

    /// Adds the text to the chat's queue; it goes once the agent's turn ends.
    private func enqueue() {
        guard let topic else { return }
        let typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        let mentions = Mention.references(typed, mentions: mentioned)
        Haptics.send()
        text = ""
        mentioned = []
        Task {
            if await model.queue("add", topic: topic, text: typed, mentions: mentions) == false {
                text = typed
            }
        }
    }

    /// The attachments that are photos, by their number from 1 as `@Photo N`
    /// names them, with their small copies.
    private var photos: [(number: Int, preview: UIImage?)] {
        attachments.enumerated().filter { $0.element.kind == .photo }.map { ($0.offset + 1, $0.element.preview) }
    }

    /// An attachment left: its `@Photo` references go, and later ones count one lower.
    private func removed(_ index: Int) {
        let rewritten = Mention.photoRemoved(text, removed: index + 1)
        if rewritten != text { text = rewritten }
    }

    /// Who else sees a shared chat, asked once each time it opens.
    private func askPeople() {
        guard !askedPeople, let topic, model.isSharedChat(topic) else { return }
        askedPeople = true
        Task { await model.refreshChatPeople(topic) }
    }

    private func send() {
        if queues {
            enqueue()
            return
        }
        if let note {
            sendNote(note)
            return
        }
        let mentions = Mention.references(text, mentions: mentioned)
        let pictures = Mention.photoReferences(text, photos: photos.map(\.number))
        model.send(
            text: text, topic: topic, replyTo: replyTo?.id, progressItem: replyItem, attachments: attachments,
            mentions: .array((mentions.array ?? []) + (pictures.array ?? [])))
        text = ""
        mentioned = []
        attachments = []
        replyTo = nil
        replyItem = nil
    }

    /// A note goes to the people it names; the draft stays until Vendetta took it.
    private func sendNote(_ note: NoteDraft) {
        guard let topic, note.blocked == nil, !model.notesSending.contains(topic) else { return }
        let typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            guard await model.addNote(topic: topic, text: typed, mentions: note.mentions) else { return }
            if text.trimmingCharacters(in: .whitespacesAndNewlines) == typed {
                text = ""
                mentioned = []
                model.setDraft("", for: topic)
            }
        }
    }

    /// Pasted pictures, videos, and files join the attachments as picked ones do, within the same ten.
    private func attach(_ pasted: PastedItems) {
        AttachButton.attach(pasted, to: $attachments, model: model)
    }
}

/// Agents and tasks matching the @ word being typed.
struct MentionPicker: View {
    @Environment(AppModel.self) private var model
    /// The chat it is typed in: a shared one lists its people first.
    var topic: String? = nil
    var term: String
    /// The message's photos, listed first.
    var photos: [(number: Int, preview: UIImage?)] = []
    var pick: (Mention) -> Void

    var body: some View {
        let pictures = photos.filter { Mention.photo($0.number).matches(term) }
        let matches = model.mentionChoices(topic: topic, term: term)
        Group {
            if matches.isEmpty && pictures.isEmpty {
                Text(term.isEmpty ? "No one to mention" : "Nothing matches “\(term)”")
                    .font(.footnote).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 44)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(pictures, id: \.number) { photo in
                            let mention = Mention.photo(photo.number)
                            Button { pick(mention) } label: {
                                HStack(spacing: 10) {
                                    Group {
                                        if let preview = photo.preview {
                                            Image(uiImage: preview).resizable().scaledToFill()
                                        } else {
                                            Image(systemName: "photo").foregroundStyle(.tint)
                                        }
                                    }
                                    .frame(width: 28, height: 28)
                                    .clipShape(RoundedRectangle(cornerRadius: 4))
                                    Text(mention.name).font(.subheadline.weight(.medium)).lineLimit(1)
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 12)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(mention.name)
                            .accessibilityHint("Names this attached photo for the agent")
                            .accessibilityIdentifier("mention-photo-\(photo.number)")
                        }
                        ForEach(matches, id: \.kindAndId) { mention in
                            Button { pick(mention) } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: mention.symbol)
                                        .foregroundStyle(mention.kind == .person ? AnyShapeStyle(Quiet.ink2) : AnyShapeStyle(.tint))
                                        .frame(width: 24)
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text(mention.name).font(.subheadline.weight(.medium)).lineLimit(1)
                                        if !mention.detail.isEmpty {
                                            Text(mention.detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                        }
                                    }
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 14)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityHint(mention.hint)
                            .accessibilityIdentifier("mention-\(mention.kind.rawValue)-\(mention.id)")
                        }
                    }
                }
                .frame(maxHeight: 220)
            }
        }
        .background(.bar)
        .task {
            // Chats' conversation keys come from history; tasks from the hub.
            if model.history.isEmpty { await model.refreshHistory() }
            if model.tasks == nil && model.state.personalHub { model.refreshTasks() }
        }
        .accessibilityIdentifier("mention-picker")
    }
}

extension Mention {
    var kindAndId: String { "\(kind.rawValue):\(id)" }

    var symbol: String {
        switch kind {
        case .person: "person.fill"
        case .agent: "person.crop.circle"
        case .task: "checklist"
        case .photo: "photo"
        }
    }

    var hint: String {
        switch kind {
        case .person: "Writes a note to this person; the agent won't see it"
        case .agent: "Mentions this agent"
        case .task: "Mentions this task"
        case .photo: "Names this attached photo for the agent"
        }
    }
}

/// Under the composer while the draft names a person: only people see it,
/// and why it cannot go yet when it carries what a note does not.
struct NoteWarning: View {
    var blocked: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Label(Mention.noteWarning, systemImage: "person.2")
                .accessibilityIdentifier("note-warning")
            if let blocked {
                Text(blocked)
                    .foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("note-blocked")
            }
        }
        .font(Quiet.Fonts.meta)
        .foregroundStyle(Quiet.muted)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Quiet.Metrics.gutter)
        .padding(.top, 8)
        .accessibilityElement(children: .combine)
    }
}

/// An attached photo open in the editor, by its place among the attachments.
struct EditingPhoto: Identifiable {
    var index: Int
    var id: Int { index }
}

extension View {
    /// Opens the attached photo `editing` names in the photo editor; Done puts
    /// the edited photo in its place, so `@Photo` references to it stay.
    func editsPhotos(_ attachments: Binding<[OutgoingAttachment]>, editing: Binding<EditingPhoto?>) -> some View {
        modifier(PhotoEditing(attachments: attachments, editing: editing))
    }
}

private struct PhotoEditing: ViewModifier {
    @Environment(AppModel.self) private var model
    @Binding var attachments: [OutgoingAttachment]
    @Binding var editing: EditingPhoto?

    func body(content: Content) -> some View {
        content.fullScreenCover(item: $editing) { editing in
            if attachments.indices.contains(editing.index), let image = UIImage(data: attachments[editing.index].data) {
                PhotoEditor(image: image) { edited in replace(editing.index, with: edited) }
                    .environment(model)
            }
        }
    }

    private func replace(_ index: Int, with image: UIImage) {
        guard attachments.indices.contains(index), attachments[index].kind == .photo else { return }
        do {
            attachments[index] = try PhotoPreparation.jpeg(from: image)
        } catch {
            model.toast = .init(text: error.localizedDescription, isError: true)
        }
    }
}

/// The slash commands the chat's agent runs, as their name is typed after a
/// `/`; picking one fills it in, ready for what it takes.
struct CommandPicker: View {
    @Environment(AppModel.self) private var model
    var topic: String
    var query: String
    var pick: (SlashCommand) -> Void

    /// Loading, or with something matching; nothing shows after a failure.
    static func shows(_ commands: AppModel.SlashCommands?, _ query: String) -> Bool {
        switch commands {
        case nil, .loading: true
        case .loaded(let all, _): !SlashCommand.matching(query, in: all).isEmpty
        case .failed: false
        }
    }

    var body: some View {
        Group {
            if case .loaded(let all, _) = model.slashCommands(topic: topic) {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(SlashCommand.matching(query, in: all)) { command in
                            Button { pick(command) } label: { row(command) }
                                .buttonStyle(.plain)
                                .accessibilityLabel([command.name, command.hint, command.description].compactMap { $0 }
                                    .filter { !$0.isEmpty }.joined(separator: ", "))
                                .accessibilityHint("Fills in this command")
                        }
                    }
                }
                .frame(maxHeight: 250)
            } else {
                HStack(spacing: 8) {
                    ProgressView()
                    Text("Loading commands…").font(.footnote).foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, minHeight: 44)
            }
        }
        .background(.bar)
        .task(id: topic) { model.loadSlashCommands(topic: topic) }
        .accessibilityIdentifier("command-picker")
    }

    private func row(_ command: SlashCommand) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                // One line that takes what the badge leaves; a long hint gives way first.
                (name(command).font(.subheadline)
                    + Text(command.hint.map { "  " + $0 } ?? "").font(.caption).foregroundColor(.secondary))
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let label = command.sourceLabel {
                    Text(label)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
                }
            }
            if !command.description.isEmpty {
                Text(command.description).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .contentShape(Rectangle())
    }

    /// `/name`, the part typed in bold.
    private func name(_ command: SlashCommand) -> Text {
        guard let range = command.matched(query) else { return Text("/" + command.name) }
        let name = command.name
        return Text("/" + name[..<range.lowerBound]) + Text(name[range]).bold() + Text(name[range.upperBound...])
    }
}

struct AttachmentTray: View {
    @Environment(AppModel.self) private var model
    @Binding var attachments: [OutgoingAttachment]
    /// A tap on a photo: opens it to edit.
    var edit: ((Int) -> Void)? = nil
    /// After an attachment was removed, at its index.
    var removed: ((Int) -> Void)? = nil

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(attachments.enumerated()), id: \.offset) { index, attachment in
                    ZStack(alignment: .topTrailing) {
                        chip(attachment)
                            .frame(width: 64, height: 64)
                            .background(Quiet.paper3)
                            .clipShape(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                            .contentShape(Rectangle())
                            .onTapGesture {
                                guard attachment.kind == .photo, let edit else { return }
                                Haptics.select()
                                edit(index)
                            }
                            .accessibilityElement(children: .ignore)
                            .accessibilityLabel(attachment.kind == .photo ? "Photo \(index + 1)" : attachment.fileName ?? "Attachment")
                            .accessibilityHint(attachment.kind == .photo && edit != nil ? "Opens it to draw on, crop, or turn" : "")
                            .accessibilityAddTraits(attachment.kind == .photo && edit != nil ? .isButton : [])
                            .accessibilityIdentifier("attachment-\(index)")
                        Button {
                            Staging.remove(attachments[index].file)
                            attachments.remove(at: index)
                            removed?(index)
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(.white)
                                .frame(width: 20, height: 20)
                                .background(Color.black.opacity(0.6), in: RoundedRectangle(cornerRadius: 4))
                                .padding(4)
                                // Drawn small, hit as large as a finger.
                                .contentShape(Rectangle().inset(by: -10))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Remove attachment")
                    }
                }
                // A video converting or a file copying, until it joins them.
                ForEach(0..<model.preparing, id: \.self) { _ in
                    VStack(spacing: 4) {
                        ProgressView().controlSize(.small)
                        Text("Preparing").font(.caption2).foregroundStyle(Quiet.muted)
                    }
                    .frame(width: 64, height: 64)
                    .background(Quiet.paper3)
                    .clipShape(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("attachment-preparing")
                }
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 4)
        }
    }

    @ViewBuilder
    private func chip(_ attachment: OutgoingAttachment) -> some View {
        if attachment.kind == .photo, let image = attachment.preview {
            Image(uiImage: image).resizable().scaledToFill()
        } else if attachment.kind == .video {
            VStack(spacing: 4) {
                Image(systemName: "video.fill").font(.title2)
                if let ms = attachment.durationMs {
                    Text(MarkFormat.duration(ms)).font(.caption2).monospacedDigit()
                }
            }
            .foregroundStyle(Quiet.ink2)
            .accessibilityLabel("Video")
        } else {
            VStack(spacing: 4) {
                Image(systemName: "doc.fill").font(.title2)
                Text(attachment.fileName ?? "File").font(.caption2).lineLimit(2)
            }
            .padding(6)
        }
    }
}

/// Hold to record and release to send; slide left to cancel, or up to lock and
/// keep recording without holding. In a locked recording the button sends.
/// Like Telegram's: while held, a large button follows the finger, the cancel
/// hint slides with it, and the lock above closes as the finger nears it.
struct VoiceButton: View {
    let recorder: VoiceRecorder
    @Binding var cancelling: Bool
    @Binding var slide: CGFloat
    /// The seconds this recording may take; nil for Vendetta's whole limit.
    var limit: Int? = nil
    /// At rest, a 32-point rounded square inside the composer's box, as the web client's.
    var boxed = false
    /// Called with the recording when it ends, by hand or at its limit.
    var send: (OutgoingAttachment) -> Void
    @State private var press: Press?
    /// This button started the recording under way, so its limit ends here.
    @State private var owns = false
    /// Where the held button sits, relative to its place: under the finger.
    @State private var offset: CGSize = .zero
    @Environment(AppModel.self) private var model

    static let cancelDistance: CGFloat = 120
    static let lockDistance: CGFloat = 100
    static let tapDuration: TimeInterval = 0.3

    /// One finger-down to finger-up.
    struct Press {
        var began = Date()
        /// The press started on a locked recording: releasing sends it.
        var sendsLocked = false
        /// Cancelled or locked mid-gesture: releasing does nothing more.
        var settled = false
    }

    private var holding: Bool { press != nil && !(press?.sendsLocked ?? false) && !recorder.locked }
    /// How far the finger has slid toward locking, 0 to 1.
    private var lift: CGFloat { min(1, max(0, -offset.height / Self.lockDistance)) }
    @ScaledMetric(relativeTo: .title) private var base: CGFloat = 34

    var body: some View {
        let base = min(base, 56)
        let big = min(base * 2.6, 96)
        let tint = cancelling ? Color.red : Color.app
        // While held, the large button and the lock draw beyond the small one's bounds.
        ZStack {
            if holding {
                LockHint(progress: lift)
                    .offset(y: -big - 34)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                ZStack {
                    Circle()
                        .fill(tint.opacity(0.22))
                        .frame(width: big * 1.3, height: big * 1.3)
                        .scaleEffect(0.8 + CGFloat(recorder.level) * 0.6)
                        .animation(.easeOut(duration: 0.12), value: recorder.level)
                    Circle()
                        .fill(tint)
                        .frame(width: big, height: big)
                    Image(systemName: "mic.fill")
                        .font(.system(size: big * 0.36, weight: .semibold))
                        .foregroundStyle(.white)
                }
                .offset(offset)
                .transition(.scale(scale: base / big).combined(with: .opacity))
            } else if boxed {
                // Locked, it sends: filled as Send is.
                RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius)
                    .fill(recorder.locked ? Color.app : Quiet.paper3)
                    .frame(width: 32, height: 32)
                Image(systemName: recorder.locked ? "arrow.up" : "mic")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(recorder.locked ? Color.white : Quiet.ink)
                    .contentTransition(.symbolEffect(.replace))
            } else {
                Circle()
                    .fill(Color.app)
                    .frame(width: base, height: base)
                Image(systemName: recorder.locked ? "arrow.up" : "mic.fill")
                    .font(.system(size: 0.47 * base, weight: .semibold))
                    .foregroundStyle(.white)
                    .contentTransition(.symbolEffect(.replace))
            }
        }
        .frame(width: boxed ? 44 : max(44, base), height: boxed ? 44 : max(44, base))
        .animation(.spring(response: 0.32, dampingFraction: 0.72), value: holding)
        .animation(.easeOut(duration: 0.15), value: cancelling)
        .animation(.snappy, value: recorder.locked)
        .zIndex(1)
        .contentShape(Circle().inset(by: -8))
        .gesture(
            // Measured in the window: the button's row moving under a still
            // finger (the keyboard hiding as recording starts) is no slide.
            DragGesture(minimumDistance: 0, coordinateSpace: .global)
                .onChanged(changed)
                .onEnded { _ in ended() }
        )
        .accessibilityElement()
        .accessibilityLabel(recorder.locked ? "Send voice message" : "Record a voice message")
        .accessibilityHint(recorder.locked ? "" : "Double-tap to start recording hands-free.")
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { recorder.locked ? sendLocked() : begin(locked: true) }
        .accessibilityIdentifier("record")
        // At its limit the recording ends as if released: what was recorded is kept.
        .onChange(of: recorder.limitReached) { _, reached in
            guard reached, owns, let note = recorder.finish() else { return }
            owns = false
            press = nil
            withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { reset() }
            send(note)
        }
        .onChange(of: recorder.active) { _, active in
            if !active { owns = false }
        }
    }

    private func changed(_ value: DragGesture.Value) {
        guard var current = press else {
            press = Press(sendsLocked: recorder.locked)
            if !recorder.locked { begin(locked: false) }
            return
        }
        guard !current.sendsLocked, !current.settled, recorder.active else { return }
        // Tracks the finger directly, one axis at a time, so nothing lags behind it.
        let x = min(0, value.translation.width)
        let y = min(0, value.translation.height)
        offset = -x > -y ? CGSize(width: x, height: 0) : CGSize(width: 0, height: max(y, -Self.lockDistance))
        slide = offset.width
        let cancel = offset.width < -Self.cancelDistance / 2
        if cancel != cancelling {
            cancelling = cancel
            Haptics.select()
        }
        if offset.width < -Self.cancelDistance {
            current.settled = true
            withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { reset() }
            _ = recorder.finish(cancel: true)
            Haptics.error()
        } else if offset.height <= -Self.lockDistance {
            current.settled = true
            withAnimation(.spring(response: 0.35, dampingFraction: 0.7)) {
                recorder.locked = true
                reset()
            }
            Haptics.success()
        }
        press = current
    }

    private func reset() {
        offset = .zero
        slide = 0
        cancelling = false
    }

    private func ended() {
        guard let current = press else { return }
        withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { reset() }
        press = nil
        if current.sendsLocked {
            sendLocked()
        } else if current.settled {
            return
        } else if Date().timeIntervalSince(current.began) < Self.tapDuration {
            // Too short to be a hold: drop it and say how recording works.
            _ = recorder.finish(cancel: true)
            model.toast = .init(text: "Hold to record. Slide up to lock.")
        } else if let note = recorder.finish() {
            send(note)
        }
    }

    private func begin(locked: Bool) {
        let seconds = limit ?? model.voiceLimit
        guard TimeInterval(seconds) >= VoiceRecorder.minDuration else {
            // A send's recordings already take all of its time.
            press?.settled = true
            Haptics.error()
            model.toast = .init(
                text: "No recording time left: this send's recordings already take \(MarkFormat.duration(model.voiceLimit * 1000)).",
                isError: true)
            return
        }
        Haptics.select()
        recorder.limit = TimeInterval(seconds)
        owns = true
        recorder.prepare()
        Task {
            if await !recorder.start() {
                press?.settled = true
                model.toast = .init(text: "Microphone access is needed for voice notes.", isError: true)
            } else if locked {
                recorder.locked = true
            }
        }
    }

    private func sendLocked() {
        if let note = recorder.finish() {
            send(note)
        } else {
            model.toast = .init(text: "Too short to send.", isError: true)
        }
    }
}

/// Above the held button: slide up to keep recording hands-free. The pill
/// shrinks as the finger nears it and the lock closes on arrival.
struct LockHint: View {
    var progress: CGFloat = 0
    @State private var nudge = false

    var body: some View {
        let closed = progress > 0.9
        VStack(spacing: 6) {
            Image(systemName: closed ? "lock.fill" : "lock.open.fill")
                .font(.body.weight(.semibold))
                .contentTransition(.symbolEffect(.replace))
            if progress < 0.6 {
                Image(systemName: "chevron.up")
                    .font(.caption.weight(.bold))
                    .offset(y: nudge ? -4 : 2)
                    .opacity(1 - progress / 0.6)
                    .transition(.opacity)
            }
        }
        .foregroundStyle(closed ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
        .frame(width: 40, height: 76 - 34 * progress)
        .background(.regularMaterial, in: Capsule())
        .overlay(Capsule().strokeBorder(Color(uiColor: .separator), lineWidth: 0.5))
        .shadow(color: .black.opacity(0.15), radius: 8, y: 2)
        .offset(y: -12 * progress)
        .animation(.snappy(duration: 0.2), value: closed)
        .onAppear {
            withAnimation(.easeInOut(duration: 0.6).repeatForever(autoreverses: true)) { nudge = true }
        }
        .accessibilityHidden(true)
    }
}

struct RecordingBar: View {
    let recorder: VoiceRecorder
    var cancelling: Bool
    /// How far the held button has slid left.
    var slide: CGFloat = 0
    /// Inside the composer's box, which is its background.
    var boxed = false
    var discard: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            if recorder.locked {
                Button(role: .destructive, action: discard) {
                    Image(systemName: "trash")
                        .font(.title3)
                        .foregroundStyle(.red)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Delete recording")
                .accessibilityIdentifier("discard-recording")
                .transition(.scale.combined(with: .opacity))
            }
            Circle().fill(.red).frame(width: 8, height: 8)
                .opacity(recorder.phase == .recording && Int(recorder.elapsed * 2) % 2 == 0 ? 1 : 0.35)
            Text(Duration.seconds(recorder.elapsed), format: .time(pattern: .minuteSecond))
                .font(.body.monospacedDigit())
                .foregroundStyle(.primary)
            TimeLeft(recorder: recorder)
            Waveform(levels: recorder.levels, tint: cancelling ? .red : .app)
                .frame(maxWidth: .infinity)
            if !recorder.locked {
                // Slides with the finger and fades out as it nears cancelling.
                SlideToCancel(cancelling: cancelling)
                    .offset(x: slide * 0.8)
                    .opacity(1 + slide / VoiceButton.cancelDistance * 0.7)
            }
        }
        .padding(.horizontal, boxed ? 6 : 12)
        .frame(minHeight: 44)
        .background(boxed ? Color.clear : Color(uiColor: .secondarySystemBackground), in: Capsule())
        .animation(.snappy, value: recorder.locked)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Recording")
    }
}

/// The time a recording has left, in its last minute: it is sent as the time runs out.
struct TimeLeft: View {
    let recorder: VoiceRecorder

    var body: some View {
        if let left = recorder.remaining {
            Text(VoiceLimit.label(left))
                .font(.caption.weight(.semibold).monospacedDigit())
                .foregroundStyle(left <= 10 ? Color.red : Color.orange)
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background((left <= 10 ? Color.red : Color.orange).opacity(0.14), in: Capsule())
                .fixedSize()
                .contentTransition(.numericText(countsDown: true))
                .accessibilityLabel("\(left) seconds left; it sends when the time runs out")
                .accessibilityIdentifier("voice-time-left")
        }
    }
}

/// Records a voice note for a chat from the list, without opening it:
/// recording starts at once, Send sends it, and Delete or swiping away drops it.
struct QuickVoiceNote: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    let title: String
    @State private var recorder = VoiceRecorder()

    var body: some View {
        VStack(spacing: 18) {
            VStack(spacing: 2) {
                Text("Voice Note").font(.headline)
                Text(title).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            }
            HStack(spacing: 10) {
                Circle().fill(.red).frame(width: 8, height: 8)
                    .opacity(recorder.phase == .recording && Int(recorder.elapsed * 2) % 2 == 0 ? 1 : 0.35)
                Text(Duration.seconds(recorder.elapsed), format: .time(pattern: .minuteSecond))
                    .font(.body.monospacedDigit())
                TimeLeft(recorder: recorder)
                Waveform(levels: recorder.levels, tint: .app)
                    .frame(maxWidth: .infinity)
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 48)
            .background(Color(uiColor: .secondarySystemBackground), in: Capsule())
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Recording")
            HStack(spacing: 48) {
                Button(role: .destructive) {
                    _ = recorder.finish(cancel: true)
                    dismiss()
                } label: {
                    Image(systemName: "trash")
                        .font(.title3)
                        .foregroundStyle(.red)
                        .frame(width: 56, height: 56)
                        .background(Color(uiColor: .secondarySystemBackground), in: Circle())
                }
                .accessibilityLabel("Delete recording")
                Button(action: send) {
                    Image(systemName: "arrow.up")
                        .font(.title2.weight(.semibold))
                        .foregroundStyle(Color.onApp)
                        .frame(width: 64, height: 64)
                        .background(Color.app, in: Circle())
                }
                .disabled(recorder.phase != .recording)
                .accessibilityLabel("Send voice note")
                .accessibilityIdentifier("send-quick-voice")
            }
            .buttonStyle(.plain)
        }
        .padding(20)
        .task {
            recorder.limit = TimeInterval(model.voiceLimit)
            if await !recorder.start() {
                model.toast = .init(text: "Microphone access is needed for voice notes.", isError: true)
                dismiss()
            }
        }
        .onChange(of: recorder.limitReached) { _, reached in
            if reached { send() }
        }
        .onDisappear { _ = recorder.finish(cancel: true) }
    }

    private func send() {
        defer { dismiss() }
        guard let note = recorder.finish() else {
            model.toast = .init(text: "Too short to send.", isError: true)
            return
        }
        // A note that fails waits in the chat, ready to send again.
        model.toast = model.isOnline
            ? .init(text: "Voice note sent to \(title)")
            : .init(text: "Offline: the voice note waits unsent in \(title).", isError: true)
        model.send(text: "", topic: topic, attachments: [note])
    }
}

/// The recent input levels as bars, newest on the right.
/// "‹ Slide to cancel", with a chevron that keeps pointing the way.
struct SlideToCancel: View {
    var cancelling: Bool
    @State private var nudge = false

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: "chevron.left")
                .font(.footnote.weight(.bold))
                .offset(x: nudge ? -3 : 1)
            Text("Slide to cancel")
                .font(.footnote.weight(.medium))
        }
        .foregroundStyle(cancelling ? Color.red : Color.secondary)
        .fixedSize()
        .onAppear {
            withAnimation(.easeInOut(duration: 0.7).repeatForever(autoreverses: true)) { nudge = true }
        }
    }
}

struct Waveform: View {
    var levels: [Float]
    var tint: Color
    @ScaledMetric(relativeTo: .body) private var height: CGFloat = 22

    var body: some View {
        Canvas { context, size in
            let count = levels.count
            guard count > 0 else { return }
            let step = size.width / CGFloat(count)
            let width = max(1.5, step * 0.55)
            for (index, level) in levels.enumerated() {
                let height = max(3, CGFloat(level) * size.height)
                let rect = CGRect(
                    x: CGFloat(index) * step + (step - width) / 2, y: (size.height - height) / 2,
                    width: width, height: height)
                let fade = 0.35 + 0.65 * Double(index) / Double(count)
                context.fill(Path(roundedRect: rect, cornerRadius: width / 2), with: .color(tint.opacity(fade)))
            }
        }
        .frame(height: height)
        .accessibilityHidden(true)
    }
}

struct CameraPicker: UIViewControllerRepresentable {
    var picked: (UIImage) -> Void
    @Environment(\.dismiss) private var dismiss

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let parent: CameraPicker
        init(_ parent: CameraPicker) { self.parent = parent }

        func imagePickerController(
            _ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
        ) {
            if let image = info[.originalImage] as? UIImage { parent.picked(image) }
            parent.dismiss()
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { parent.dismiss() }
    }
}

/// Modes beside the message field: talk instead of typing.
struct ComposerModes: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    /// Icon-only, for the working line.
    var compact = false

    var body: some View {
        if compact {
            HStack(spacing: 6) { buttons }
        } else {
            HStack(spacing: 8) {
                buttons
                Spacer()
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)
        }
    }

    @ViewBuilder
    private var buttons: some View {
        // Simple mode keeps voice notes, not Voice mode.
        if model.voiceModeOn && !model.simple {
            Button {
                Haptics.select()
                model.startVoiceMode(topic: topic)
            } label: {
                mode("Voice", symbol: "waveform", active: false)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Voice")
            .accessibilityHint("Talk with the agent and hear its replies")
            .accessibilityIdentifier("voice-mode")
        }
    }

    @ViewBuilder
    private func mode(_ text: String, symbol: String, active: Bool) -> some View {
        if compact {
            // A bare icon, the working line's height: 44 points around it take the tap.
            Image(systemName: symbol)
                .font(.footnote.weight(.medium))
                .foregroundStyle(active ? Quiet.ink : Quiet.ink2)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        } else {
            Chip(text, symbol: symbol, active: active)
                .frame(minHeight: 32)
                .contentShape(Rectangle())
        }
    }
}


/// The composer's message field: a growing text view that shows Markdown
/// styled and also takes pasted images. Paste from the edit menu or Cmd+V
/// attaches each copied image as a photo and pastes any text as Markdown. The
/// pasteboard is read only in the paste the person chose, so iOS asks no more
/// than it does for any paste. `text` is the Markdown the field says.
struct ComposerField: UIViewRepresentable {
    @Environment(AppModel.self) private var model
    @Binding var text: String
    @Binding var focused: Bool
    var placeholder: String
    /// The display names of a shared chat's people: each `@Name` shows as a chip, as `@Photo N` does.
    var chips: [String] = []
    var maxLines = 8
    /// Fills the height it is given, as the full-screen editors do, instead of growing.
    var fills = false
    var textStyle: UIFont.TextStyle = .callout
    /// The format bar's link to the field; the Format menu works without one.
    var editor: RichEditor? = nil
    /// Told whether the text takes more than one line, for the expand button.
    var multiline: ((Bool) -> Void)? = nil
    /// Called with the pictures, videos, and files a paste carried, in pasteboard order.
    var pasted: (PastedItems) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> PastingTextView {
        let view = PastingTextView()
        view.delegate = context.coordinator
        view.textStyle = textStyle
        view.adjustsFontForContentSizeCategory = true
        view.textColor = Quiet.inkUI
        view.backgroundColor = .clear
        view.accessibilityIdentifier = "composer"
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        // Always scrollable: a long text scrolls inside the field once it
        // reaches its height, and the caret stays in view while typing.
        view.isScrollEnabled = true
        view.alwaysBounceVertical = fills
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.setContentHuggingPriority(fills ? .defaultLow : .defaultHigh, for: .vertical)
        view.pasted = { context.coordinator.parent.pasted($0) }
        // Cmd+K with nothing selected opens the search, as on the web; a full-screen editor keeps it for links.
        if !fills { view.search = { context.coordinator.parent.model.openSearch() } }
        view.chipNames = chips
        view.setMarkdown(text)
        view.markPhotoReferences()
        context.coordinator.markdown = text
        view.editor = editor
        editor?.view = view
        return view
    }

    func updateUIView(_ view: PastingTextView, context: Context) {
        context.coordinator.parent = self
        if context.coordinator.markdown != text {
            context.coordinator.markdown = text
            view.chipNames = chips
            view.setMarkdown(text)
            view.markPhotoReferences()
        } else if view.chipNames != chips {
            view.chipNames = chips
            view.markPhotoReferences()
        }
        if view.editor !== editor {
            view.editor = editor
            editor?.view = view
        }
        view.placeholder = placeholder
        view.accessibilityLabel = placeholder
        // Focus follows the binding; the next layout pass takes the first responder.
        if focused, !view.isFirstResponder {
            DispatchQueue.main.async { if view.window != nil { view.becomeFirstResponder() } }
        } else if !focused, view.isFirstResponder {
            DispatchQueue.main.async { view.resignFirstResponder() }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView view: PastingTextView, context: Context) -> CGSize? {
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil } ?? UIScreen.main.bounds.width
        let line = view.baseFont.lineHeight
        let fitted = view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let lines = fitted > line * 1.6
        if lines != context.coordinator.multiline {
            context.coordinator.multiline = lines
            let report = multiline
            DispatchQueue.main.async { report?(lines) }
        }
        if fills, let height = proposal.height, height.isFinite { return CGSize(width: width, height: max(ceil(line), height)) }
        return CGSize(width: width, height: Self.height(fitted: fitted, line: line, maxLines: maxLines, screen: UIScreen.main.bounds.height))
    }

    /// The field grows with its text to `maxLines` lines, at most 40% of the
    /// screen, and scrolls inside itself past that.
    static func height(fitted: CGFloat, line: CGFloat, maxLines: Int, screen: CGFloat) -> CGFloat {
        let limit = max(ceil(line), min(ceil(line * CGFloat(maxLines)), floor(screen * 0.4)))
        return max(ceil(line), min(ceil(fitted), limit))
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: ComposerField
        /// The Markdown last read from or shown in the field.
        var markdown = ""
        var multiline: Bool?
        init(_ parent: ComposerField) { self.parent = parent }

        func textViewDidChange(_ view: UITextView) {
            guard let view = view as? PastingTextView else { return }
            view.updatePlaceholder()
            view.markPhotoReferences()
            let markdown = view.markdown
            self.markdown = markdown
            if parent.text != markdown { parent.text = markdown }
            view.invalidateIntrinsicContentSize()
            view.followCaretSoon()
        }

        func textView(_ view: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String) -> Bool {
            guard let view = view as? PastingTextView else { return true }
            // A delete that cuts into an `@Photo N` takes all of it, as a chip goes.
            if text.isEmpty, let chip = view.photoReference(touching: range), chip != range {
                view.textStorage.replaceCharacters(in: chip, with: "")
                view.selectedRange = NSRange(location: chip.location, length: 0)
                view.finishEdit(NSRange(location: chip.location, length: 0))
                return false
            }
            return view.handleBlockEdit(range, replacement: text)
        }

        func textViewDidChangeSelection(_ view: UITextView) {
            guard let view = view as? PastingTextView else { return }
            // The caret moved: a style switched where it was no longer holds.
            if view.switchedStyle != nil, view.selectedRange != view.switchedAt { view.switchedStyle = nil }
            view.changedFormats()
        }

        func textViewDidBeginEditing(_ view: UITextView) {
            if !parent.focused { parent.focused = true }
        }

        func textViewDidEndEditing(_ view: UITextView) {
            if parent.focused { parent.focused = false }
        }

        /// The text's menu gains Format: every style, block, and link.
        func textView(_ view: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]) -> UIMenu? {
            guard let view = view as? PastingTextView else { return nil }
            let on = view.activeFormats()
            let format = UIMenu(
                title: "Format", image: UIImage(systemName: "textformat"),
                children: RichFormat.allCases.map { item in
                    UIAction(title: item.title, image: UIImage(systemName: item.symbol), state: on.contains(item) ? .on : .off) { _ in
                        view.apply(item)
                    }
                })
            return UIMenu(children: suggestedActions + [format])
        }
    }
}

/// A text view whose Paste also accepts images, videos, and files, and which
/// reads and writes its styled text as Markdown.
final class PastingTextView: UITextView {
    var pasted: ((PastedItems) -> Void)?
    /// Opens the search, which Cmd+K does with nothing selected.
    var search: (() -> Void)?
    /// A style switched at the caret, for what is typed there next: UIKit types with the
    /// style of the text before the caret, not `typingAttributes`, so this view inserts it.
    var switchedStyle: [NSAttributedString.Key: Any]?
    /// Where the caret was when the style was switched.
    var switchedAt = NSRange(location: NSNotFound, length: 0)

    /// What the keyboard types: in the style switched at the caret, when one was. UIKit types
    /// with the style of the text before the caret, and its own insertText may skip the
    /// delegate; a line break stays UIKit's, for the lists' handling.
    override func insertText(_ text: String) {
        if !text.contains("\n"), !typeInSwitchedStyle(selectedRange, text) { return }
        super.insertText(text)
    }
    /// People's names drawn as chips beside `@Photo N`, longest first.
    var chipNames: [String] = [] {
        didSet {
            guard chipNames != oldValue else { return }
            let names = chipNames.filter { !$0.isEmpty }.sorted { $0.count > $1.count }.map(NSRegularExpression.escapedPattern(for:))
            chipPattern = names.isEmpty ? Self.photoReference
                : (try? NSRegularExpression(pattern: "@Photo [0-9]+|@(?:\(names.joined(separator: "|")))(?![\\p{L}\\p{N}])"))
                    ?? Self.photoReference
        }
    }
    private(set) var chipPattern = PastingTextView.photoReference
    var placeholder = "" {
        didSet { placeholderLabel.text = placeholder }
    }
    weak var editor: RichEditor?
    var textStyle: UIFont.TextStyle = .callout {
        didSet { baseFont = .preferredFont(forTextStyle: textStyle) }
    }
    /// The font plain text is in; styles derive from it.
    private(set) var baseFont: UIFont = .preferredFont(forTextStyle: .callout) {
        didSet {
            font = baseFont
            placeholderLabel.font = baseFont
        }
    }
    private let placeholderLabel = UILabel()

    init() {
        super.init(frame: .zero, textContainer: nil)
        placeholderLabel.font = .preferredFont(forTextStyle: .callout)
        placeholderLabel.adjustsFontForContentSizeCategory = true
        placeholderLabel.textColor = Quiet.mutedUI
        placeholderLabel.isAccessibilityElement = false
        placeholderLabel.translatesAutoresizingMaskIntoConstraints = false
        addSubview(placeholderLabel)
        NSLayoutConstraint.activate([
            placeholderLabel.leadingAnchor.constraint(equalTo: leadingAnchor),
            placeholderLabel.topAnchor.constraint(equalTo: topAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func traitCollectionDidChange(_ previous: UITraitCollection?) {
        super.traitCollectionDidChange(previous)
        // Dynamic Type: the styled text is redrawn in the new size.
        guard previous?.preferredContentSizeCategory != traitCollection.preferredContentSizeCategory else { return }
        baseFont = .preferredFont(forTextStyle: textStyle)
        let selection = selectedRange
        StyledText.restyle(textStorage, in: NSRange(location: 0, length: textStorage.length), font: baseFont)
        selectedRange = selection
    }

    override var keyCommands: [UIKeyCommand]? {
        (super.keyCommands ?? []) + [
            UIKeyCommand(title: "Bold", action: #selector(formatBold), input: "b", modifierFlags: .command),
            UIKeyCommand(title: "Italic", action: #selector(formatItalic), input: "i", modifierFlags: .command),
            UIKeyCommand(title: "Code", action: #selector(formatCode), input: "e", modifierFlags: .command),
            // Cmd+K links the selected text; with nothing selected it opens the search, as on the web.
            search != nil && selectedRange.length == 0
                ? UIKeyCommand(title: "Search", action: #selector(openSearch), input: "k", modifierFlags: .command)
                : UIKeyCommand(title: "Link", action: #selector(formatLink), input: "k", modifierFlags: .command),
            UIKeyCommand(title: "Strikethrough", action: #selector(formatStrike), input: "x", modifierFlags: [.command, .shift]),
        ]
    }

    @objc private func formatBold() { apply(.bold) }
    @objc private func formatItalic() { apply(.italic) }
    @objc private func formatCode() { apply(.code) }
    @objc private func formatLink() { apply(.link) }
    @objc private func openSearch() {
        resignFirstResponder()
        search?()
    }
    @objc private func formatStrike() { apply(.strike) }

    func updatePlaceholder() {
        placeholderLabel.isHidden = !text.isEmpty
    }

    private var laidOutHeight: CGFloat = 0

    override func layoutSubviews() {
        super.layoutSubviews()
        // The field grew or shrank under the caret: keep it in view.
        if bounds.height != laidOutHeight {
            laidOutHeight = bounds.height
            if isFirstResponder { followCaret() }
        }
    }

    /// After the layout pass the edit starts, so the caret's place is known.
    func followCaretSoon() {
        DispatchQueue.main.async { [weak self] in self?.followCaret() }
    }

    /// Scrolls the caret into view when the text is taller than the field.
    func followCaret() {
        guard let end = selectedTextRange?.end else { return }
        let caret = caretRect(for: end)
        guard !caret.isNull, !caret.isInfinite, caret.height > 0 else { return }
        let height = bounds.height
        let top = contentOffset.y
        var target = top
        if caret.maxY + 2 > top + height {
            target = caret.maxY + 2 - height
        } else if caret.minY - 2 < top {
            target = caret.minY - 2
        }
        // The laid-out content can lag the text just set: measure it.
        let content = max(contentSize.height, sizeThatFits(CGSize(width: bounds.width, height: .greatestFiniteMagnitude)).height)
        target = min(max(0, target), max(0, content - height))
        if abs(target - top) > 0.5 { setContentOffset(CGPoint(x: contentOffset.x, y: target), animated: false) }
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        // `hasImages` and `contains` only detect types: they read nothing and ask nothing.
        if action == #selector(paste(_:)), isEditable, PastedItems.hasMedia(UIPasteboard.general) { return true }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        let board = UIPasteboard.general
        guard PastedItems.hasMedia(board) else {
            // Text goes in as Markdown, styled.
            if let string = board.string { return insertMarkdown(string) }
            return super.paste(sender)
        }
        let split = PastedItems(board.items)
        if !split.text.isEmpty { insertMarkdown(split.text) }
        if !split.images.isEmpty || !split.files.isEmpty || split.dropped > 0 { pasted?(split) }
    }

    /// What is copied is the selection's Markdown, so it pastes back styled.
    override func copy(_ sender: Any?) {
        let markdown = selectedMarkdown
        super.copy(sender)
        if let markdown { UIPasteboard.general.string = markdown }
    }

    override func cut(_ sender: Any?) {
        let markdown = selectedMarkdown
        super.cut(sender)
        if let markdown { UIPasteboard.general.string = markdown }
    }

    private var selectedMarkdown: String? {
        selectedRange.length > 0 ? StyledText.markdown(textStorage.attributedSubstring(from: selectedRange)) : nil
    }
}

/// A paste's items split into images, files such as videos, and text: an
/// item with an image is that image alone (a picture copied from Safari also
/// carries its address), an item with a video or other file is that file, and
/// the text of the others is joined by line, in pasteboard order. Items that
/// are none of these are counted, so the paste can say what it left out.
struct PastedItems {
    struct File {
        var data: Data
        var type: UTType

        /// What it is called once attached.
        var name: String {
            (type.conforms(to: .movie) ? "Pasted video" : "Pasted file") + (type.preferredFilenameExtension.map { ".\($0)" } ?? "")
        }
    }

    var images: [UIImage] = []
    var files: [File] = []
    var text = ""
    var dropped = 0

    /// The types a paste attaches beyond images; detected without reading.
    static let fileTypes: [UTType] = [.movie, .video, .mpeg4Movie, .quickTimeMovie, .appleProtectedMPEG4Video, .avi, .pdf]

    static func hasMedia(_ board: UIPasteboard) -> Bool {
        board.hasImages || board.contains(pasteboardTypes: fileTypes.map(\.identifier))
    }

    init(_ items: [[String: Any]]) {
        var texts: [String] = []
        for item in items {
            if let image = Self.image(in: item) {
                images.append(image)
            } else if let file = Self.file(in: item) {
                files.append(file)
            } else if let string = Self.text(in: item) {
                texts.append(string)
            } else if !item.isEmpty {
                dropped += 1
            }
        }
        text = texts.joined(separator: "\n")
    }

    /// A video, a PDF, or another file's bytes; never text, a picture, or a link.
    private static func file(in item: [String: Any]) -> File? {
        for (identifier, value) in item {
            guard let type = UTType(identifier), let data = value as? Data,
                type.conforms(to: .data), !type.conforms(to: .text), !type.conforms(to: .image), !type.conforms(to: .url)
            else { continue }
            return File(data: data, type: type)
        }
        return nil
    }

    private static func image(in item: [String: Any]) -> UIImage? {
        for (type, value) in item where UTType(type)?.conforms(to: .image) == true {
            if let image = value as? UIImage { return image }
            if let data = value as? Data, let image = UIImage(data: data) { return image }
        }
        return nil
    }

    private static func text(in item: [String: Any]) -> String? {
        for type in [UTType.utf8PlainText, .plainText, .text] {
            if let string = item[type.identifier] as? String { return string }
            if let data = item[type.identifier] as? Data, let string = String(data: data, encoding: .utf8) { return string }
        }
        for (type, value) in item where UTType(type)?.conforms(to: .text) == true {
            if let string = value as? String { return string }
        }
        if let url = item[UTType.url.identifier] as? URL { return url.absoluteString }
        return nil
    }
}

extension NSAttributedString.Key {
    /// An `@Photo N` drawn as a chip in the composer.
    static let photoChip = NSAttributedString.Key("vendetta.photoChip")
}

extension PastingTextView {
    static let photoReference = try! NSRegularExpression(pattern: "@Photo [0-9]+")

    /// Draws each `@Photo N`, and each person's `@Name`, as a chip, and what
    /// was one and no longer is as text again.
    func markPhotoReferences() {
        let storage = textStorage
        let whole = NSRange(location: 0, length: storage.length)
        let found = chipPattern.matches(in: storage.string, range: whole).map(\.range)
        var stale: [NSRange] = []
        storage.enumerateAttribute(.photoChip, in: whole) { value, range, _ in
            if value != nil, !found.contains(range) { stale.append(range) }
        }
        let fresh = found.filter { range in
            var effective = NSRange()
            return storage.attribute(.photoChip, at: range.location, effectiveRange: &effective) == nil || effective != range
        }
        guard !stale.isEmpty || !fresh.isEmpty else { return }
        let selection = selectedRange
        storage.beginEditing()
        for range in stale {
            storage.removeAttribute(.photoChip, range: range)
            StyledText.restyle(storage, in: range, font: baseFont)
        }
        for range in fresh {
            storage.addAttributes([
                .photoChip: true,
                .backgroundColor: tintColor.withAlphaComponent(0.14),
                .foregroundColor: tintColor as UIColor,
            ], range: range)
        }
        storage.endEditing()
        selectedRange = selection
        // What is typed after a chip is plain text.
        if typingAttributes[.photoChip] != nil {
            typingAttributes = StyledText.typingAttributes(storage, at: selection.location, font: baseFont)
        }
    }

    /// The `@Photo N` a delete of `range` cuts into, if any.
    func photoReference(touching range: NSRange) -> NSRange? {
        let whole = NSRange(location: 0, length: textStorage.length)
        return chipPattern.matches(in: textStorage.string, range: whole).map(\.range).first { chip in
            NSIntersectionRange(chip, range).length > 0
        }
    }
}

/// The composer's buttons beside the field, from what it holds and the chat's turn.
struct ComposerButtons: OptionSet {
    let rawValue: Int
    static let stop = ComposerButtons(rawValue: 1)
    static let queue = ComposerButtons(rawValue: 2)
    static let send = ComposerButtons(rawValue: 4)
    static let voice = ComposerButtons(rawValue: 8)

    init(rawValue: Int) { self.rawValue = rawValue }

    /// While the turn runs and nothing is typed or attached: Stop, beside the voice button.
    /// Once text is typed: Queue beside Send, never in Simple mode; with attachments, Send alone.
    /// Where Vendetta transcribes nothing, Send stands in for the voice button.
    init(recording: Bool, running: Bool, drafted: Bool, canSend: Bool, attached: Bool, simple: Bool,
         note: Bool, queues: Bool, transcription: Bool) {
        var shown: ComposerButtons = []
        if !recording, running, !drafted { shown.insert(.stop) }
        if !recording, running, canSend, !attached, !simple, !note { shown.insert(.queue) }
        if !recording && (drafted || queues || (!transcription && !running)) {
            shown.insert(.send)
        } else if transcription || recording {
            shown.insert(.voice)
        }
        self = shown
    }
}
