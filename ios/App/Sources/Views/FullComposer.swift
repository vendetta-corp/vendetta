import VendettaKit
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// The composer's +: a photo or video from the library, a photo from the
/// camera, or a file, each joining `attachments`, ten at most. A video goes as
/// a video, converted when it must be; a file over 20 MB uploads first;
/// whatever cannot be attached says why.
struct AttachButton: View {
    @Environment(AppModel.self) private var model
    @Binding var attachments: [OutgoingAttachment]
    @State private var picked: [PhotosPickerItem] = []
    @State private var showPhotos = false
    @State private var showCamera = false
    @State private var showFiles = false

    var body: some View {
        Menu {
            Button { showPhotos = true } label: { Label("Photo Library", systemImage: "photo.on.rectangle") }
            if UIImagePickerController.isSourceTypeAvailable(.camera) {
                Button { showCamera = true } label: { Label("Camera", systemImage: "camera") }
            }
            Button { showFiles = true } label: { Label("File", systemImage: "doc") }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(Quiet.ink2)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel("Attach")
        .accessibilityIdentifier("attach")
        .photosPicker(isPresented: $showPhotos, selection: $picked, maxSelectionCount: 10, matching: .any(of: [.images, .videos]))
        .onChange(of: picked) { _, items in load(items) }
        .fullScreenCover(isPresented: $showCamera) {
            CameraPicker { image in
                if let photo = try? PhotoPreparation.jpeg(from: image) { attachments.append(photo) }
            }
            .ignoresSafeArea()
        }
        .fileImporter(isPresented: $showFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result else { return }
            let room = max(0, 10 - attachments.count - model.preparing)
            if urls.count > room { model.toast = Self.tooMany }
            Self.prepare(urls.prefix(room).map { url -> () async throws -> OutgoingAttachment in { try await FilePreparation.attachment(at: url) } }, into: $attachments, model: model)
        }
    }

    static var tooMany: AppModel.Toast { AppModel.Toast(text: "A message takes at most 10 attachments.", isError: true) }
    static var tooLarge: AppModel.Toast {
        AppModel.Toast(text: "A message's videos and files over 20 MB take 1 GB together at most.", isError: true)
    }

    private func load(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        let room = max(0, 10 - attachments.count - model.preparing)
        if items.count > room { model.toast = Self.tooMany }
        Self.prepare(items.prefix(room).map { item -> () async throws -> OutgoingAttachment in { try await Self.attachment(item) } }, into: $attachments, model: model)
        picked = []
    }

    /// Prepares files in order, each joining the attachments once ready
    /// while the tray shows them preparing; each that can't says why.
    @MainActor
    static func prepare(
        _ jobs: [() async throws -> OutgoingAttachment], into attachments: Binding<[OutgoingAttachment]>, model: AppModel
    ) {
        guard !jobs.isEmpty else { return }
        model.preparing += jobs.count
        Task {
            for job in jobs {
                do {
                    let attachment = try await job()
                    // Its uploads go whole in one send: at most what a send takes.
                    if attachment.uploads, OutgoingAttachment.uploadBytes(attachments.wrappedValue + [attachment]) > OutgoingAttachment.maxUploadBytes {
                        Staging.remove(attachment.file)
                        model.toast = tooLarge
                    } else {
                        attachments.wrappedValue.append(attachment)
                    }
                } catch {
                    model.toast = .init(text: error.localizedDescription, isError: true)
                }
                model.preparing -= 1
            }
        }
    }

    /// A picked video as the library's file, converted only when it must be;
    /// a picked photo as JPEG.
    static func attachment(_ item: PhotosPickerItem) async throws -> OutgoingAttachment {
        if item.supportedContentTypes.contains(where: { $0.conforms(to: .movie) }) {
            guard let movie = try await item.loadTransferable(type: PickedMovie.self) else { throw MediaError.unreadable }
            do {
                return try await FilePreparation.attachment(at: movie.url, owned: true)
            } catch {
                Staging.remove(movie.url)
                throw error
            }
        }
        guard let data = try await item.loadTransferable(type: Data.self) else { throw MediaError.unreadable }
        return try PhotoPreparation.jpeg(from: data)
    }

    /// Pasted pictures, videos, and files join the attachments as picked ones
    /// do, within the same ten; what a paste could not take says so.
    @MainActor
    static func attach(_ pasted: PastedItems, to attachments: Binding<[OutgoingAttachment]>, model: AppModel) {
        let room = max(0, 10 - attachments.wrappedValue.count - model.preparing)
        var taken = 0
        for image in pasted.images.prefix(room) {
            taken += 1
            do {
                attachments.wrappedValue.append(try PhotoPreparation.jpeg(from: image))
            } catch {
                model.toast = .init(text: error.localizedDescription, isError: true)
            }
        }
        let files = pasted.files.prefix(room - taken).map { file -> () async throws -> OutgoingAttachment in
            {
                let url = try Staging.write(file.data, name: file.name)
                do {
                    return try await FilePreparation.attachment(at: url, owned: true)
                } catch {
                    Staging.remove(url)
                    throw error
                }
            }
        }
        prepare(files, into: attachments, model: model)
        if pasted.images.count + pasted.files.count > room {
            model.toast = tooMany
        } else if pasted.dropped > 0 {
            model.toast = .init(text: "Part of what you pasted can't be attached.", isError: true)
        }
    }
}

/// The formats above the keyboard in the full-screen editors, the ones on at
/// the selection tinted.
struct FormatBar: View {
    let editor: RichEditor

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 2) {
                ForEach(RichFormat.allCases) { format in
                    let on = editor.active.contains(format)
                    Button {
                        Haptics.select()
                        editor.apply(format)
                    } label: {
                        Image(systemName: format.symbol)
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(on ? Color.app : Quiet.ink2)
                            .frame(width: 40, height: 40)
                            .background(on ? Quiet.paper3 : Color.clear, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(format.title.replacingOccurrences(of: "…", with: ""))
                    .accessibilityAddTraits(on ? .isSelected : [])
                    .accessibilityIdentifier("format-\(format.rawValue)")
                }
            }
            .padding(.horizontal, 4)
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        .frame(height: 44)
        // Chips scrolled out of view take no taps meant for the buttons beside them.
        .clipped()
        .contentShape(Rectangle())
    }
}

/// A full-screen editor: the bar `top` gives, the text filling the screen with
/// the keyboard up, the attachments, the `middle` row (the new chat's choices),
/// the format bar, then attach, what goes `beside`, and voice, or the `actions`
/// a non-empty text or an attachment shows in its place.
struct FullEditor<Top: View, Middle: View, Actions: View>: View {
    @Environment(AppModel.self) private var model
    @Binding var text: String
    @Binding var attachments: [OutgoingAttachment]
    var placeholder: String
    /// Takes attachments: the + and pasted images.
    var attaches = true
    /// A finished voice note; nil offers none.
    var voice: ((OutgoingAttachment) -> Void)?
    /// Shown before voice or the actions whether or not there is anything to
    /// send, as the new chat's To Master.
    var beside: ((_ canSend: Bool) -> AnyView)? = nil
    @ViewBuilder var top: () -> Top
    /// A row of its own above the format bar, as the new chat's choices.
    @ViewBuilder var middle: () -> Middle
    @ViewBuilder var actions: (_ canSend: Bool) -> Actions
    @State private var editor = RichEditor()
    @State private var focused = true
    @State private var recorder = VoiceRecorder()
    @State private var cancelRecording = false
    @State private var recordingSlide: CGFloat = 0
    @State private var editing: EditingPhoto?

    private var canSend: Bool {
        // A video still preparing goes with the message, so it waits for it.
        (!text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty) && model.preparing == 0
    }

    var body: some View {
        VStack(spacing: 0) {
            top()
            ComposerField(
                text: $text, focused: $focused, placeholder: placeholder, fills: true, textStyle: .body, editor: editor
            ) { pasted in
                guard attaches else {
                    model.toast = .init(text: "This message can't take attachments.", isError: true)
                    return
                }
                AttachButton.attach(pasted, to: $attachments, model: model)
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .frame(maxHeight: .infinity, alignment: .top)
            .accessibilityIdentifier("full-composer")
            if !attachments.isEmpty || model.preparing > 0 {
                AttachmentTray(attachments: $attachments, edit: { editing = EditingPhoto(index: $0) }) { index in
                    let rewritten = Mention.photoRemoved(text, removed: index + 1)
                    if rewritten != text { text = rewritten }
                }
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            middle()
            Hairline()
            FormatBar(editor: editor)
                .padding(.horizontal, 4)
            HStack(alignment: .center, spacing: 4) {
                if recorder.active {
                    RecordingBar(recorder: recorder, cancelling: cancelRecording, slide: recordingSlide, boxed: true) {
                        _ = recorder.finish(cancel: true)
                        Haptics.select()
                    }
                    .transition(.move(edge: .trailing).combined(with: .opacity))
                } else {
                    if attaches { AttachButton(attachments: $attachments) }
                    Spacer(minLength: 0)
                    beside?(canSend)
                }
                if let voice, !canSend || recorder.active, model.listing.transcription {
                    VoiceButton(recorder: recorder, cancelling: $cancelRecording, slide: $recordingSlide, boxed: true) { note in
                        voice(note)
                    }
                    .transition(.scale.combined(with: .opacity))
                } else {
                    actions(canSend)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
        }
        .background(Quiet.paper)
        .animation(.quietMotion, value: canSend)
        .animation(.quietMotion, value: recorder.active)
        .animation(.quietMotion, value: attachments.count)
        .onDisappear { _ = recorder.finish(cancel: true) }
        .editsPhotos($attachments, editing: $editing)
    }
}

/// The square send arrow, filled when there is something to send.
struct SendArrow: View {
    var enabled: Bool
    var busy = false
    var label = "Send"
    var id = "send"
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack {
                if busy {
                    ProgressView().tint(.white)
                } else {
                    Image(systemName: "arrow.up").font(.system(size: 14, weight: .semibold))
                }
            }
            .foregroundStyle(enabled ? Color.white : Quiet.muted)
            .frame(width: 44, height: 44)
            .background(enabled ? Color.app : Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled || busy)
        .accessibilityLabel(label)
        .accessibilityIdentifier(id)
    }
}

/// The chat composer's text in full screen, as Telegram's expand: the same
/// send, attachments, and voice, with the format bar; collapse returns.
struct ExpandedComposer: View {
    @Environment(\.dismiss) private var dismiss
    @Binding var text: String
    @Binding var attachments: [OutgoingAttachment]
    var placeholder: String
    var title: String
    var send: () -> Void
    var voice: ((OutgoingAttachment) -> Void)?

    var body: some View {
        FullEditor(text: $text, attachments: $attachments, placeholder: placeholder, voice: voice.map { voice in
            { note in
                voice(note)
                dismiss()
            }
        }) {
            HStack(spacing: 8) {
                Text(title).font(.headline).foregroundStyle(Quiet.ink).lineLimit(1)
                Spacer(minLength: 8)
                Button {
                    dismiss()
                } label: {
                    Image(systemName: "arrow.down.right.and.arrow.up.left")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Quiet.muted)
                        .frame(width: 32, height: 32)
                        .contentShape(Rectangle().inset(by: -6))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Collapse")
                .accessibilityIdentifier("collapse-composer")
            }
            // Collapse sits where expand was: the top-right corner.
            .padding(.leading, 16)
            .padding(.trailing, 8)
            .frame(minHeight: 52)
            Hairline()
        } middle: {
            EmptyView()
        } actions: { canSend in
            SendArrow(enabled: canSend) {
                send()
                dismiss()
            }
        }
    }
}
