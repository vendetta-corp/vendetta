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
    @FocusState private var focused: Bool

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
            if recorder.recording {
                RecordingBar(recorder: recorder, cancelling: cancelRecording)
            } else {
                HStack(alignment: .bottom, spacing: 8) {
                    Menu {
                        Button { showPhotos = true } label: { Label("Photo Library", systemImage: "photo.on.rectangle") }
                        if UIImagePickerController.isSourceTypeAvailable(.camera) {
                            Button { showCamera = true } label: { Label("Camera", systemImage: "camera") }
                        }
                        Button { showFiles = true } label: { Label("File", systemImage: "doc") }
                    } label: {
                        Image(systemName: "plus.circle.fill")
                            .font(.system(size: 28))
                            .symbolRenderingMode(.hierarchical)
                    }
                    .accessibilityLabel("Attach")
                    .accessibilityIdentifier("attach")
                    TextField(placeholder, text: $text, axis: .vertical)
                        .lineLimit(1...8)
                        .focused($focused)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                        .accessibilityIdentifier("composer")
                    if canSend {
                        Button(action: send) {
                            Image(systemName: "arrow.up.circle.fill")
                                .font(.system(size: 32))
                        }
                        .accessibilityLabel("Send")
                        .accessibilityIdentifier("send")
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
        }
        .background(.bar)
        .animation(.snappy(duration: 0.2), value: canSend)
        .animation(.snappy, value: replyTo?.id)
        .animation(.snappy, value: attachments.count)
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
    }

    private var placeholder: String {
        if replyTo?.replyPrompt == true { return "Your answer" }
        return topic == nil ? "Message Muxscope" : "Message"
    }

    private func send() {
        model.send(text: text, topic: topic, replyTo: replyTo?.id, attachments: attachments)
        text = ""
        attachments = []
        replyTo = nil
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

/// Hold to record, slide left to cancel, release to send.
struct VoiceButton: View {
    let recorder: VoiceRecorder
    @Binding var cancelling: Bool
    var send: (OutgoingAttachment) -> Void
    @State private var holding = false
    @Environment(AppModel.self) private var model

    var body: some View {
        Image(systemName: "mic.circle.fill")
            .font(.system(size: 32))
            .foregroundStyle(holding ? Color.red : Color.accentColor)
            .scaleEffect(holding ? 1.25 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.6), value: holding)
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        if !holding {
                            holding = true
                            Haptics.select()
                            Task {
                                if await !recorder.start() {
                                    holding = false
                                    model.toast = .init(text: "Microphone access is needed for voice notes.", isError: true)
                                }
                            }
                        }
                        let cancel = value.translation.width < -80
                        if cancel != cancelling {
                            cancelling = cancel
                            Haptics.select()
                        }
                    }
                    .onEnded { _ in
                        holding = false
                        let note = recorder.finish(cancel: cancelling)
                        cancelling = false
                        if let note { send(note) }
                    }
            )
            .accessibilityLabel("Hold to record a voice message")
            .accessibilityIdentifier("record")
    }
}

struct RecordingBar: View {
    let recorder: VoiceRecorder
    var cancelling: Bool

    var body: some View {
        HStack(spacing: 12) {
            Circle().fill(.red).frame(width: 10, height: 10)
                .opacity(Int(recorder.elapsed * 2) % 2 == 0 ? 1 : 0.3)
            Text(Duration.seconds(recorder.elapsed), format: .time(pattern: .minuteSecond))
                .font(.body.monospacedDigit())
            Waveform(level: recorder.level)
            Spacer()
            Label(cancelling ? "Release to cancel" : "Slide to cancel", systemImage: "chevron.left")
                .font(.footnote)
                .foregroundStyle(cancelling ? Color.red : Color.secondary)
        }
        .padding(.horizontal, 16)
        .frame(height: 52)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Recording")
    }
}

struct Waveform: View {
    var level: Float
    @State private var history: [Float] = Array(repeating: 0, count: 24)

    var body: some View {
        HStack(spacing: 2) {
            ForEach(Array(history.enumerated()), id: \.offset) { _, value in
                Capsule().fill(Color.red.opacity(0.7))
                    .frame(width: 3, height: 4 + CGFloat(value) * 22)
            }
        }
        .frame(height: 28)
        .onChange(of: level) { _, level in
            history.removeFirst()
            history.append(level)
        }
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
