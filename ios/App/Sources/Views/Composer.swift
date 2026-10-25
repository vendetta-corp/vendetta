import MuxscopeKit
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

struct Composer: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    @Binding var replyTo: Message?
    @State private var text = ""
    @State private var attachments: [OutgoingAttachment] = []
    @State private var picked: [PhotosPickerItem] = []
    @State private var showPhotos = false
    @State private var showCamera = false
    @State private var showFiles = false
    @State private var recorder = VoiceRecorder()
    @State private var cancelRecording = false
    /// Agents and tasks picked with @, referenced when the message goes.
    @State private var mentioned: [Mention] = []
    @FocusState private var focused: Bool
    /// Sends go to the chat's queue, for after the agent's turn.
    @Binding var queueMode: Bool
    /// The modes row shows above the field unless the working line carries it.
    var showsModes = true
    /// Icons stop growing before they crowd out the text.
    @ScaledMetric(relativeTo: .title) private var iconSize: CGFloat = 28

    private var canSend: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty
    }

    var body: some View {
        VStack(spacing: 0) {
            Divider()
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
                .padding(.horizontal, 12)
                .padding(.top, 8)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            if !attachments.isEmpty {
                AttachmentTray(attachments: $attachments)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            if let term = focused && !recorder.active ? Mention.typing(in: text) : nil {
                MentionPicker(term: term) { mention in
                    Haptics.select()
                    text = mention.inserted(into: text)
                    mentioned.append(mention)
                }
                .transition(.move(edge: .bottom).combined(with: .opacity))
            } else if !recorder.active && showsModes {
                ComposerModes(topic: topic, queueMode: $queueMode)
            }
            // The voice button keeps its place while recording, so its gesture
            // survives the bar replacing the text field.
            HStack(alignment: .bottom, spacing: 8) {
                if recorder.active {
                    RecordingBar(recorder: recorder, cancelling: cancelRecording) {
                        _ = recorder.finish(cancel: true)
                        Haptics.select()
                    }
                    .transition(.move(edge: .trailing).combined(with: .opacity))
                } else {
                    Menu {
                        Button { showPhotos = true } label: { Label("Photo Library", systemImage: "photo.on.rectangle") }
                        if UIImagePickerController.isSourceTypeAvailable(.camera) {
                            Button { showCamera = true } label: { Label("Camera", systemImage: "camera") }
                        }
                        Button { showFiles = true } label: { Label("File", systemImage: "doc") }

                    } label: {
                        Image(systemName: "plus.circle.fill")
                            .font(.system(size: min(iconSize, 40)))
                            .symbolRenderingMode(.hierarchical)
                            .frame(minWidth: 44, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel("Attach")
                    .accessibilityIdentifier("attach")
                    TextField(placeholder, text: $text, axis: .vertical)
                        .lineLimit(1...8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .focused($focused)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                        .accessibilityIdentifier("composer")
                }
                if canSend && !recorder.active {
                    Button(action: queueMode && attachments.isEmpty ? enqueue : send) {
                        Image(systemName: queueMode && attachments.isEmpty ? "clock.arrow.circlepath" : "arrow.up.circle.fill")
                            .font(.system(size: min(iconSize * 1.25, 50)))
                            .frame(minWidth: 44, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel(queueMode && attachments.isEmpty ? "Add to Queue" : "Send")
                    .accessibilityIdentifier("send")
                    .contextMenu {
                        if topic != nil && attachments.isEmpty {
                            Button(action: send) { Label("Send Now", systemImage: "arrow.up.circle") }
                            Button(action: enqueue) {
                                Label("Add to Queue", systemImage: "clock.arrow.circlepath")
                            }
                        }
                    }
                    .transition(.scale.combined(with: .opacity))
                } else {
                    VoiceButton(recorder: recorder, cancelling: $cancelRecording) { note in
                        model.send(text: "", topic: topic, replyTo: replyTo?.id, attachments: [note])
                        replyTo = nil
                    }
                    .transition(.scale.combined(with: .opacity))
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
        }
        .background(.bar)
        .animation(.snappy(duration: 0.2), value: canSend)
        .animation(.snappy(duration: 0.25), value: recorder.active)
        .animation(.snappy, value: replyTo?.id)
        .animation(.snappy, value: attachments.count)
        .onChange(of: recorder.limitReached) { _, reached in
            guard reached, let note = recorder.finish() else { return }
            model.send(text: "", topic: topic, replyTo: replyTo?.id, attachments: [note])
            replyTo = nil
        }
        .onDisappear { _ = recorder.finish(cancel: true) }
        .photosPicker(isPresented: $showPhotos, selection: $picked, maxSelectionCount: 10, matching: .images)
        .onChange(of: picked) { _, items in load(items) }
        .fullScreenCover(isPresented: $showCamera) {
            CameraPicker { image in
                if let photo = try? PhotoPreparation.jpeg(from: image) { attachments.append(photo) }
            }
            .ignoresSafeArea()
        }
        .fileImporter(isPresented: $showFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result else { return }
            for url in urls.prefix(10 - attachments.count) {
                do {
                    attachments.append(try DocumentPreparation.attachment(at: url))
                } catch {
                    model.toast = .init(text: error.localizedDescription, isError: true)
                }
            }
        }
        .onChange(of: replyTo?.id) { _, id in if id != nil { focused = true } }
        .onAppear { if text.isEmpty { text = model.draft(topic) } }
        .onChange(of: text) { _, text in model.setDraft(text, for: topic) }
    }

    private var placeholder: String {
        if replyTo?.replyPrompt == true { return "Your answer" }
        if queueMode { return "Queue for after this turn" }
        return topic == nil ? "Message Muxscope" : "Message"
    }

    /// Adds the text to the chat's queue; it goes once the agent's turn ends.
    private func enqueue() {
        guard let topic else { return }
        let typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        let queued = Mention.expand(typed, mentions: currentMentions)
        Haptics.send()
        text = ""
        mentioned = []
        Task {
            if await model.queue("add", topic: topic, text: queued) == false {
                text = typed
            }
        }
    }

    private func send() {
        model.send(text: Mention.expand(text, mentions: currentMentions), topic: topic, replyTo: replyTo?.id, attachments: attachments)
        text = ""
        mentioned = []
        attachments = []
        replyTo = nil
    }

    /// Picked mentions with what's known now, such as a conversation key that
    /// loaded after the pick; the name stays as typed.
    private var currentMentions: [Mention] {
        let now = Dictionary(model.mentions().map { ($0.kindAndId, $0) }, uniquingKeysWith: { first, _ in first })
        return mentioned.map { mention in
            var mention = mention
            if let fresh = now[mention.kindAndId] { mention.reference = fresh.reference }
            return mention
        }
    }

    private func load(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        Task {
            for item in items.prefix(10 - attachments.count) {
                guard let data = try? await item.loadTransferable(type: Data.self) else { continue }
                do {
                    attachments.append(try PhotoPreparation.jpeg(from: data))
                } catch {
                    model.toast = .init(text: error.localizedDescription, isError: true)
                }
            }
            picked = []
        }
    }
}

/// Agents and tasks matching the @ word being typed.
struct MentionPicker: View {
    @Environment(AppModel.self) private var model
    var term: String
    var pick: (Mention) -> Void

    var body: some View {
        let matches = Array(model.mentions().filter { $0.matches(term) }.prefix(30))
        Group {
            if matches.isEmpty {
                Text(term.isEmpty ? "No agents or tasks to mention" : "Nothing matches “\(term)”")
                    .font(.footnote).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 44)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(matches, id: \.kindAndId) { mention in
                            Button { pick(mention) } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: mention.kind == .agent ? "person.crop.circle" : "checklist")
                                        .foregroundStyle(.tint).frame(width: 24)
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
                            .accessibilityHint(mention.kind == .agent ? "Mentions this agent" : "Mentions this task")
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
}

struct AttachmentTray: View {
    @Binding var attachments: [OutgoingAttachment]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(attachments.enumerated()), id: \.offset) { index, attachment in
                    ZStack(alignment: .topTrailing) {
                        Group {
                            if attachment.kind == .photo, let image = UIImage(data: attachment.data) {
                                Image(uiImage: image).resizable().scaledToFill()
                            } else {
                                VStack(spacing: 4) {
                                    Image(systemName: "doc.fill").font(.title2)
                                    Text(attachment.fileName ?? "File").font(.caption2).lineLimit(2)
                                }
                                .padding(6)
                            }
                        }
                        .frame(width: 72, height: 72)
                        .background(Color(uiColor: .secondarySystemBackground))
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        Button {
                            attachments.remove(at: index)
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .symbolRenderingMode(.palette)
                                .foregroundStyle(.white, .black.opacity(0.6))
                        }
                        .padding(4)
                        .accessibilityLabel("Remove attachment")
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }
}

/// Hold to record and release to send; slide left to cancel, or up to lock and
/// keep recording without holding. In a locked recording the button sends.
struct VoiceButton: View {
    let recorder: VoiceRecorder
    @Binding var cancelling: Bool
    var send: (OutgoingAttachment) -> Void
    @State private var press: Press?
    /// How far the finger has slid toward locking, 0 to 1.
    @State private var lift: CGFloat = 0
    @Environment(AppModel.self) private var model

    static let cancelDistance: CGFloat = 90
    static let lockDistance: CGFloat = 70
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
    @ScaledMetric(relativeTo: .title) private var base: CGFloat = 34

    var body: some View {
        let base = min(base, 56)
        ZStack {
            if holding {
                Circle()
                    .fill(cancelling ? Color.red.opacity(0.18) : Color.accentColor.opacity(0.18))
                    .frame(width: base * 1.9, height: base * 1.9)
                    .scaleEffect(1 + CGFloat(recorder.level) * 0.5)
                    .animation(.easeOut(duration: 0.1), value: recorder.level)
                LockHint(progress: lift)
                    .offset(y: -base * 2.3 - lift * 28)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            Circle()
                .fill(cancelling ? Color.red : Color.accentColor)
                .frame(width: holding ? base * 1.5 : base, height: holding ? base * 1.5 : base)
            Image(systemName: recorder.locked ? "arrow.up" : "mic.fill")
                .font(.system(size: (holding ? 0.65 : 0.47) * base, weight: .semibold))
                .foregroundStyle(.white)
                .contentTransition(.symbolEffect(.replace))
        }
        .frame(width: max(44, base), height: max(44, base))
        .animation(.spring(response: 0.3, dampingFraction: 0.7), value: holding)
        .animation(.snappy, value: recorder.locked)
        .contentShape(Circle().inset(by: -8))
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged(changed)
                .onEnded { _ in ended() }
        )
        .accessibilityElement()
        .accessibilityLabel(recorder.locked ? "Send voice message" : "Record a voice message")
        .accessibilityHint(recorder.locked ? "" : "Double-tap to start recording hands-free.")
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { recorder.locked ? sendLocked() : begin(locked: true) }
        .accessibilityIdentifier("record")
    }

    private func changed(_ value: DragGesture.Value) {
        guard var current = press else {
            press = Press(sendsLocked: recorder.locked)
            if !recorder.locked { begin(locked: false) }
            return
        }
        guard !current.sendsLocked, !current.settled, recorder.active else { return }
        withAnimation(.interactiveSpring(response: 0.25, dampingFraction: 0.8)) {
            lift = min(1, max(0, -value.translation.height / Self.lockDistance))
        }
        let cancel = value.translation.width < -Self.cancelDistance / 2
        if cancel != cancelling {
            cancelling = cancel
            Haptics.select()
        }
        if value.translation.width < -Self.cancelDistance {
            current.settled = true
            cancelling = false
            _ = recorder.finish(cancel: true)
            Haptics.error()
        } else if value.translation.height < -Self.lockDistance {
            current.settled = true
            withAnimation(.spring(response: 0.35, dampingFraction: 0.6)) {
                recorder.locked = true
                lift = 0
            }
            Haptics.success()
        }
        press = current
    }

    private func ended() {
        guard let current = press else { return }
        withAnimation(.snappy) { lift = 0 }
        press = nil
        cancelling = false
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
        Haptics.select()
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

/// Shown above the button while holding: slide up to keep recording hands-free.
/// Slide up to lock: rises with the finger, and the lock closes as it nears.
struct LockHint: View {
    var progress: CGFloat = 0
    @State private var nudge = false

    var body: some View {
        VStack(spacing: 4) {
            Image(systemName: progress > 0.85 ? "lock.fill" : "lock.open.fill")
                .font(.footnote)
                .scaleEffect(1 + progress * 0.35)
                .contentTransition(.symbolEffect(.replace))
            Image(systemName: "chevron.up").font(.caption2.weight(.bold))
                .offset(y: nudge ? -3 : 2)
                .opacity(1 - progress)
        }
        .foregroundStyle(progress > 0.85 ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
        .onAppear {
            withAnimation(.easeInOut(duration: 0.6).repeatForever(autoreverses: true)) { nudge = true }
        }
        .padding(.vertical, 10)
        .frame(width: 36)
        .background(.regularMaterial, in: Capsule())
        .shadow(color: .black.opacity(0.12), radius: 6, y: 2)
        .accessibilityHidden(true)
    }
}

struct RecordingBar: View {
    let recorder: VoiceRecorder
    var cancelling: Bool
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
            Waveform(levels: recorder.levels, tint: cancelling ? .red : .accentColor)
                .frame(maxWidth: .infinity)
            if !recorder.locked {
                Label("Cancel", systemImage: "chevron.left")
                    .labelStyle(.titleAndIcon)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(cancelling ? Color.red : Color.secondary)
                    .fixedSize()
            }
        }
        .padding(.horizontal, 12)
        .frame(minHeight: 44)
        .background(Color(uiColor: .secondarySystemBackground), in: Capsule())
        .animation(.snappy, value: recorder.locked)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Recording")
    }
}

/// The recent input levels as bars, newest on the right.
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

/// Modes beside the message field: talk instead of typing, and, in agent
/// chats, queue messages for after the agent's turn.
struct ComposerModes: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    @Binding var queueMode: Bool
    /// Icon-only, for the working line.
    var compact = false

    var body: some View {
        if compact {
            HStack(spacing: 6) { buttons }
                .labelStyle(.iconOnly)
                .font(.footnote.weight(.medium))
                .buttonStyle(.bordered)
                .controlSize(.small)
        } else {
            HStack(spacing: 8) {
                buttons
                Spacer()
            }
            .font(.footnote.weight(.medium))
            .buttonStyle(.bordered)
            .controlSize(.small)
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    @ViewBuilder
    private var buttons: some View {
        Button {
            Haptics.select()
            model.startVoiceMode(topic: topic)
        } label: {
            Label("Voice", systemImage: "waveform")
        }
        .accessibilityHint("Talk with the agent and hear its replies")
        .accessibilityIdentifier("voice-mode")
        if topic != nil {
            Toggle(isOn: $queueMode) {
                Label(queueMode ? "Queue on" : "Queue", systemImage: "clock.arrow.circlepath")
            }
            .toggleStyle(.button)
            .tint(queueMode ? .orange : nil)
            .accessibilityHint("Sends wait until the agent's turn ends")
            .accessibilityIdentifier("queue-mode")
        }
    }
}
