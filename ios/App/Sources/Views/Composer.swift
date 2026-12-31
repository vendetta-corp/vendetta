import VendettaKit
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

struct Composer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.pickerSpace) private var pickerSpace
    @Environment(\.scenePhase) private var phase
    let topic: String?
    @Binding var replyTo: Message?
    /// A Progress item replied to instead, as the strip and cards offer.
    @Binding var replyItem: ProgressReply?
    @State private var text = ""
    /// Saves the draft once typing pauses: every chat row shows drafts, so a
    /// save per keystroke would redraw them all.
    @State private var drafting: Task<Void, Never>?
    @State private var attachments: [OutgoingAttachment] = []
    /// This composer, as its chat's feed knows who set its reply (`ChatFeed.reply`).
    @State private var me = UUID()
    /// The agent's model, effort and context use, for the row under the field.
    var facts = ChatFacts()
    /// Opens the agent's info sheet, where its model and effort change.
    var inspect: () -> Void = {}
    static let expandWidth: CGFloat = 32

    /// The quoted message's quote and who wrote it, as its chat keeps them
    /// (`ChatFeed.replyQuote`): an edit or a growing turn while the owner
    /// writes quotes it again.
    private var replyQuote: QuoteLine {
        replyTo.flatMap { model.feed($0.topic).replyQuote } ?? QuoteLine(text: "Message", from: nil)
    }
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
    /// The agent is starting: what is sent waits here until it is ready.
    var starting = false
    /// The chat is a group: @ names its agents, and only text and files go in it.
    var group: GroupView?
    /// Whether the text would ask nobody of it.
    @State private var nobody = WorkedOut<Unasked, Bool>()

    private struct Unasked: Equatable { var topic: String, text: String, reply: String?, members: [String] }

    /// Something is typed or attached: Send shows, enabled once it can go.
    private var drafted: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty
    }

    private var canSend: Bool {
        if let note {
            return note.blocked == nil && !model.notesSending.contains(topic ?? "")
        }
        // A video still preparing goes with the message, so it waits for it; a draft on its way to the queue goes once.
        return drafted && model.preparing == 0 && model.queueing[topic ?? ""] == nil
    }

    /// Which of Stop, Queue, Send, and the voice button show now.
    private var buttons: ComposerButtons {
        ComposerButtons(
            recording: recorder.active, running: running && topic != nil, drafted: drafted, canSend: canSend,
            attached: !attachments.isEmpty, note: note != nil || group != nil,
            transcription: group == nil && (model.listing.transcription || model.listing.transcriptionAway != nil))
    }

    /// The draft names a person of this shared chat: it goes to them as a note.
    private var note: NoteDraft? {
        model.noteDraft(topic: topic, text: text, attachments: attachments.count, replying: replying)
    }

    /// Talking instead of typing: while nothing is written and no talk is on.
    private var offersVoice: Bool {
        model.voiceModeOn && group == nil && !drafted && !starting && model.voiceMode?.topic != topic && !model.callTalks(to: topic)
    }

    /// One row is all the box may be.
    private var short: Bool { pickerSpace?.short == true }

    /// The message box quotes a message or a Progress item.
    private var replying: Bool { replyTo != nil || replyItem != nil }

    /// The names @ has nothing more to list for: those picked for this message, its photos' and the chat's people's.
    private var finished: [String] {
        mentioned.map(\.name) + photos.map { Mention.photo($0.number).name } + (group?.members.map(\.name) ?? []) + peopleNames
    }

    /// What of a chat's @ is being typed.
    private var mentioning: String? { focused && !recorder.active ? Mention.typing(in: text, finished: finished) : nil }

    /// Whether what is written would ask no agent of the group, which it says before it goes.
    private var asksNobody: Bool {
        guard let topic, let group, canSend, mentioning == nil else { return false }
        return nobody(Unasked(topic: topic, text: text, reply: replyTo?.id, members: group.members.map(\.name))) {
            model.state.groupAsksNobody($0.topic, $0.text, reply: $0.reply)
        }
    }

    /// The chat's people, for the field's chips.
    private var peopleNames: [String] { model.people(of: topic).map(\.display_name) }

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                if let replyTo {
                    HStack {
                        ReplyQuote(text: replyQuote.text, from: replyQuote.from)
                        Spacer()
                        Button {
                            self.replyTo = nil
                        } label: {
                            Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(Quiet.ink2)
                                .frame(width: 36, height: 36).tapArea(above: 4, below: 4, sides: 4)
                        }
                        .accessibilityLabel("Cancel reply")
                    }
                    .padding(.horizontal, 14)
                    .padding(.top, short ? 2 : 10)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                } else if let replyItem {
                    HStack {
                        ProgressItemQuote(text: replyItem.text)
                        Spacer()
                        Button {
                            self.replyItem = nil
                        } label: {
                            Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(Quiet.ink2)
                                .frame(width: 36, height: 36).tapArea(above: 4, below: 4, sides: 4)
                        }
                        .accessibilityLabel("Cancel reply")
                        .accessibilityIdentifier("cancel-progress-reply")
                    }
                    .padding(.horizontal, 14)
                    .padding(.top, short ? 2 : 10)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                }
                if !attachments.isEmpty || model.preparing > 0 {
                    AttachmentTray(attachments: $attachments, edit: { editing = EditingPhoto(index: $0) }, removed: removed)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            .modifier(GivesWay(part: .attached, space: pickerSpace))
            // Commands do not go as replies, so none are offered while replying.
            if let topic, group == nil, let query = focused && !recorder.active && !replying ? SlashCommand.typing(in: text) : nil,
               CommandPicker.shows(model.slashCommands(topic: topic), query) {
                CommandPicker(topic: topic, query: query) { command in
                    Haptics.select()
                    text = command.inserted
                }
                .transition(.move(edge: .bottom).combined(with: .opacity))
            } else if let term = mentioning {
                MentionPicker(topic: topic, term: term, members: group?.members, photos: photos) { mention in
                    Haptics.select()
                    text = mention.inserted(into: text)
                    // Photos are named by their place, read again as the message
                    // goes; people by the text, as a note.
                    if mention.kind == .agent || mention.kind == .task { mentioned.append(mention) }
                }
                .onAppear(perform: askPeople)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            VStack(spacing: 0) {
                if let note, !recorder.active, !short {
                    NoteWarning(blocked: note.blocked)
                        .transition(.opacity)
                }
                if let group, !short { GroupNote(note: group.note, readBy: group.readBy, asksNobody: asksNobody).transition(.opacity) }
                // Where one row is all that fits over the keyboard, the tools stand beside the text, not under it.
                let row = short ? AnyLayout(HStackLayout(alignment: .bottom, spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
                row {
                    if !recorder.active {
                        ComposerField(
                            text: $text, focused: $focused, placeholder: placeholder, chips: peopleNames, most: pickerSpace?.text ?? .infinity,
                            multiline: { lines in withAnimation(.quietMotion) { multiline = lines } }, pasted: attach
                        )
                        .frame(maxWidth: .infinity, alignment: .leading)
                        // A text of several lines leaves its top-right corner to the expand button.
                        .padding(.trailing, multiline ? Self.expandWidth - 6 : 0)
                        .padding(.horizontal, 14)
                        .padding(.top, short ? 4 : 12)
                        .padding(.bottom, 4)
                        .frame(minHeight: short ? PickerSpace.row : nil)
                        // The room around the text writes too.
                        .contentShape(Rectangle())
                        .onTapGesture { focused = true }
                        .accessibilityIdentifier("composer")
                        .overlay(alignment: .topTrailing) {
                            if multiline {
                                Button {
                                    Haptics.select()
                                    expanded = true
                                } label: {
                                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                                        .font(.system(size: 12, weight: .semibold))
                                        .foregroundStyle(Quiet.ink2)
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
                    }
                    // The voice button keeps its place at the row's end while recording, so its gesture
                    // survives the bar replacing the rest of the row.
                    HStack(spacing: 0) {
                        if recorder.active {
                            RecordingBar(recorder: recorder, cancelling: cancelRecording, slide: recordingSlide, boxed: true) {
                                _ = recorder.finish(cancel: true)
                                Haptics.select()
                            }
                            .transition(.move(edge: .trailing).combined(with: .opacity))
                        } else {
                            AttachButton(attachments: $attachments)
                            // The agent never sees a note: what it runs with makes room for who does.
                            if short, let note {
                                NoteWarning(blocked: note.blocked, beside: true)
                            } else if group == nil {
                                ComposerSettings(facts: facts, mode: model.feed(topic).topic?.permissionMode, open: inspect)
                            }
                            // Beside the text they are as wide as they need to be.
                            if !short { Spacer(minLength: 4) }
                            if offersVoice { VoiceModeButton(topic: topic) }
                        }
                        actionButtons
                    }
                    .padding(.horizontal, 4)
                    .padding(.bottom, short ? 0 : 4)
                }
            }
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .global).minY } action: { pickerSpace?.box = $0 }
        }
        .animation(.quietMotion, value: canSend)
        .animation(.quietMotion, value: running)
        .animation(.quietMotion, value: recorder.active)
        .animation(.quietMotion, value: replyTo?.id)
        .animation(.quietMotion, value: replyItem)
        .animation(.quietMotion, value: attachments.count)
        .animation(.quietMotion, value: note != nil)
        .onChange(of: recorder.active) { pickerSpace?.recording = recorder.active }
        .onDisappear {
            // A link to this chat leaves the recording going; one that takes the chat away keeps it.
            if model.forms.moving, recorder.active, let note = recorder.finish() { keepVoice(note) }
            _ = recorder.finish(cancel: true)
            pickerSpace?.recording = false
        }
        .fullScreenCover(isPresented: $expanded) {
            ExpandedComposer(
                text: $text, attachments: $attachments, placeholder: placeholder,
                title: topic.map { model.listing.displayName($0) } ?? "Vendetta", send: send,
                voice: group == nil && (model.listing.transcription || model.listing.transcriptionAway != nil) ? { note in
                    model.send(text: "", topic: topic, replyTo: replyTo?.replyID, progressItem: replyItem, attachments: [note])
                    replyTo = nil
                    replyItem = nil
                } : nil,
                keptVoice: keepVoice
            )
            .environment(model)
            // A screen of its own, whatever room the chat behind it has.
            .environment(\.pickerSpace, nil)
        }
        .onChange(of: replyTo?.id) { _, id in if id != nil { focused = true } }
        .onChange(of: [replyTo?.topic, replyTo?.id], initial: true) { old, new in
            if old[0] != new[0] || new[1] == nil { model.feed(old[0]).composerGone(me, model.state) }
            if let id = new[1] { model.feed(new[0]).reply(to: id, by: me, model.state) }
        }
        .onChange(of: replyItem) { _, item in if item != nil { focused = true } }
        .onAppear {
            if text.isEmpty { text = model.draft(topic) }
            takeForward()
            if attachments.isEmpty { attachments = model.draftAttachments(topic) }
            #if DEBUG
            // `MUX_OPEN_COMPOSER=attached|photo|full|typing`: a photo attached, opened to edit, the full composer, or the draft being typed on.
            if let shown = ProcessInfo.processInfo.environment["MUX_OPEN_COMPOSER"] {
                let photo = UIGraphicsImageRenderer(size: CGSize(width: 900, height: 1200)).image { drawing in
                    UIColor.systemIndigo.setFill()
                    drawing.fill(CGRect(x: 0, y: 0, width: 900, height: 1200))
                    UIColor.systemOrange.setFill()
                    drawing.cgContext.fillEllipse(in: CGRect(x: 250, y: 300, width: 400, height: 400))
                }
                if let data = photo.jpegData(compressionQuality: 0.8) {
                    attachments = [OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: data, preview: photo)]
                }
                if shown == "photo" { editing = EditingPhoto(index: 0) }
                if shown == "full" { expanded = true }
                if shown == "typing" { (attachments, focused) = ([], true) }
            }
            #endif
            // A kept draft may already name someone.
            if text.contains("@") { askPeople() }
        }
        // A chat opened before its state arrived learns only then that it is shared.
        .onChange(of: model.isSharedChat(topic)) { _, shared in
            if shared && text.contains("@") { askPeople() }
        }
        .onChange(of: model.draftForward?.id) { _, _ in takeForward() }
        .onChange(of: model.queuedDraft) { _, taken in if let taken, taken.topic == topic { queued(taken.text) } }
        .onChange(of: attachments) { _, attachments in model.setDraftAttachments(attachments, for: topic) }
        .editsPhotos($attachments, editing: $editing)
        .onChange(of: text) { _, text in
            drafting?.cancel()
            drafting = Task {
                try? await Task.sleep(nanoseconds: 400_000_000)
                if !Task.isCancelled { model.setDraft(text, for: topic) }
            }
        }
        // iOS may end the app any time after it leaves the screen, before typing's pause is over.
        .onChange(of: phase) { _, phase in if phase != .active { model.setDraft(text, for: topic) } }
        .onDisappear {
            drafting?.cancel()
            model.setDraft(text, for: topic)
            // A reply left pending stops its chat quoting once no composer shows it.
            model.feed(replyTo?.topic).composerGone(me, model.state)
        }
    }

    /// A forward's draft for this chat, put in the field in place of what it held (it already follows that).
    private func takeForward() {
        guard let forward = model.draftForward, forward.topic == ChatState.key(topic) else { return }
        model.draftForward = nil
        drafting?.cancel()
        text = forward.text
        // Files may have come with it.
        attachments = model.draftAttachments(topic)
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
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Quiet.ink)
                    .composerDisc(Quiet.paper3)
            }
            .buttonStyle(.plain)
            .opacity(model.interrupting.contains(topic) ? 0.5 : 1)
            .disabled(model.interrupting.contains(topic))
            .accessibilityLabel("Stop")
            .accessibilityHint(group == nil ? "Ends the agent's turn; it keeps running" : "Stop all: end what the agents do for the group")
            .accessibilityIdentifier("stop-turn")
            .transition(.scale.combined(with: .opacity))
        }
        // While the turn runs with text typed: Queue for after it, beside Send, quieter than it.
        if shown.contains(.queue) {
            Button(action: enqueue) {
                Image(systemName: "text.badge.plus")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(Quiet.ink)
                    .composerDisc(Quiet.paper3)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Queue for after this turn")
            .accessibilityHint("Sends it once the agent's turn ends")
            .accessibilityIdentifier("queue-turn")
            .transition(.scale.combined(with: .opacity))
        }
        // The voice button stays in one branch, so a recording's hold survives.
        if shown.contains(.send) {
            // Where Vendetta transcribes nothing, Send stands in for the voice button.
            Button(action: send) {
                Image(systemName: "arrow.up")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(canSend ? Color.onApp : Quiet.muted)
                    .composerDisc(canSend ? Color.app : Quiet.paper3)
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
            .accessibilityLabel(note == nil ? "Send" : "Send note")
            .accessibilityHint(note == nil ? "" : "Only the people it names see it")
            .accessibilityIdentifier("send")
            .transition(.scale.combined(with: .opacity))
        } else if shown.contains(.voice) {
            voiceButton
        }
    }

    @ViewBuilder
    private var voiceButton: some View {
        if !model.listing.transcription, let away = model.listing.transcriptionAway {
            Button {
                Haptics.error()
                model.toast = AppModel.Toast(text: away, isError: true)
            } label: {
                Image(systemName: "mic")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(Quiet.muted)
                    .composerDisc(Quiet.paper3)
                    .opacity(0.45)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Voice note unavailable")
            .accessibilityHint(away)
            .accessibilityIdentifier("voice-away")
            .transition(.scale.combined(with: .opacity))
        } else {
            VoiceButton(recorder: recorder, cancelling: $cancelRecording, slide: $recordingSlide, boxed: true) { note in
                model.send(text: "", topic: topic, replyTo: replyTo?.replyID, progressItem: replyItem, attachments: [note])
                replyTo = nil
                replyItem = nil
            }
            .transition(.scale.combined(with: .opacity))
        }
    }

    private var placeholder: String {
        if replyTo?.replyPrompt == true || replyTo?.question != nil { return "Your answer" }
        // Who else reads what is written here.
        if let readers = model.feed(topic).topic?.shares.map(\.name), !readers.isEmpty {
            return "\(readers.formatted(.list(type: .and))) can read this chat"
        }
        return topic == nil ? "Message Vendetta" : "Message"
    }

    /// Adds the text to the chat's queue; it goes once the agent's turn ends.
    private func enqueue() {
        guard let topic else { return }
        let typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty, model.queueing[topic] == nil else { return }
        let mentions = Mention.references(typed, mentions: mentioned)
        Haptics.send()
        drafting?.cancel()
        Task { await model.queueDraft(text, topic: topic, mentions: mentions) }
    }

    /// The server took the draft into the queue: it leaves the box, unless the owner changed it since.
    private func queued(_ typed: String) {
        guard text.trimmingCharacters(in: .whitespacesAndNewlines) == typed else { return }
        drafting?.cancel()
        text = ""
        model.setDraft("", for: topic)
        mentioned = []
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

    /// A note a link cut off stays unsent in this chat.
    private func keepVoice(_ note: OutgoingAttachment) {
        model.send(text: "", topic: topic, replyTo: replyTo?.replyID, progressItem: replyItem, attachments: [note], held: true)
    }

    private func send() {
        if let note {
            sendNote(note)
            return
        }
        // The full-screen editor's Send too: the draft is on its way to the queue.
        guard model.queueing[topic ?? ""] == nil else { return }
        let mentions = Mention.references(text, mentions: mentioned)
        let pictures = Mention.photoReferences(text, photos: photos.map(\.number))
        model.send(
            text: text, topic: topic, replyTo: replyTo?.replyID, progressItem: replyItem, attachments: attachments,
            mentions: .array((mentions.array ?? []) + (pictures.array ?? [])), draft: true)
        drafting?.cancel()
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

extension View {
    /// A round button of the message box: drawn at 34 points, tapped at 44.
    func composerDisc(_ fill: Color) -> some View {
        frame(width: 34, height: 34).background(fill, in: Circle()).frame(width: 44, height: 44).contentShape(Rectangle())
    }
}

/// The composer's buttons under the field, from what it holds and the chat's turn.
struct ComposerButtons: OptionSet {
    let rawValue: Int
    static let stop = ComposerButtons(rawValue: 1)
    static let queue = ComposerButtons(rawValue: 2)
    static let send = ComposerButtons(rawValue: 4)
    static let voice = ComposerButtons(rawValue: 8)

    init(rawValue: Int) { self.rawValue = rawValue }

    /// While the turn runs and nothing is typed or attached: Stop, beside the voice button.
    /// Once text is typed: Queue beside Send; with attachments, Send alone.
    /// Where Vendetta transcribes nothing, Send stands in for the voice button.
    init(recording: Bool, running: Bool, drafted: Bool, canSend: Bool, attached: Bool,
         note: Bool, transcription: Bool) {
        var shown: ComposerButtons = []
        if !recording, running, !drafted { shown.insert(.stop) }
        if !recording, running, canSend, !attached, !note { shown.insert(.queue) }
        if !recording && (drafted || (!transcription && !running)) {
            shown.insert(.send)
        } else if transcription || recording {
            shown.insert(.voice)
        }
        self = shown
    }
}
