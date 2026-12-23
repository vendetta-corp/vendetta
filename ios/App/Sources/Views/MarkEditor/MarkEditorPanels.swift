import AVFoundation
import SwiftUI
import UIKit
import VendettaKit

/// Under the picture, ready to send: what goes, optional words or a spoken reply, and Send.
struct SendPanel: View {
    @Binding var draft: MarkDraft
    /// The pictures it sends.
    var pictureCount: Int
    var sending: Bool
    var problem: String?
    let recorder: VoiceRecorder
    @Binding var cancelling: Bool
    @Binding var slide: CGFloat
    /// Vendetta can transcribe a spoken reply.
    var voice: Bool
    /// The seconds the send's recordings leave for the reply.
    var voiceLeft: Int
    var recorded: (OutgoingAttachment) -> Void
    var discardVoice: () -> Void
    var send: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            let pictures = pictureCount
            let spoken = draft.marks.filter { $0.voice != nil }.count
            Text(
                [
                    "\(draft.marks.count == 1 ? "1 mark" : "\(draft.marks.count) marks")\(pictures > 0 ? " on \(pictures == 1 ? "1 picture" : "\(pictures) pictures")" : "")",
                    spoken > 0 ? "\(spoken) spoken" : nil,
                ].compactMap { $0 }.joined(separator: " · ")
            )
            .secondFont()
            .foregroundStyle(.secondary)
            HStack(alignment: .bottom, spacing: 10) {
                if recorder.active {
                    RecordingBar(recorder: recorder, cancelling: cancelling, slide: slide) {
                        _ = recorder.finish(cancel: true)
                    }
                } else if let clip = draft.replyVoice {
                    AudioBubble(blob: clip, owner: false)
                    Button(role: .destructive, action: discardVoice) { Image(systemName: "trash") }
                        .accessibilityLabel("Delete spoken reply")
                    Spacer(minLength: 0)
                } else {
                    TextField("Add a message (optional)", text: $draft.text, axis: .vertical)
                        .lineLimit(1...5)
                        .textFieldStyle(.roundedBorder)
                        .accessibilityIdentifier("marks-text")
                }
                if voice, draft.replyVoice == nil, draft.text.isEmpty || recorder.active {
                    VoiceButton(recorder: recorder, cancelling: $cancelling, slide: $slide, limit: voiceLeft, send: recorded)
                        .accessibilityIdentifier("marks-voice")
                }
                if sending {
                    ProgressView().frame(width: 44, height: 34)
                } else if !recorder.active {
                    Button(action: send) {
                        Image(systemName: "arrow.up.circle.fill").font(.system(size: 32))
                    }
                    .accessibilityLabel("Send marks")
                    .accessibilityIdentifier("marks-send-confirm")
                }
            }
            if let problem {
                Label(problem, systemImage: "exclamationmark.triangle")
                    .font(.footnote)
                    .foregroundStyle(.red)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(white: 0.08))
    }
}

struct NumberBadge: View {
    let number: Int
    var selected = false

    var body: some View {
        Text("\(number)")
            .font(.caption.bold().monospacedDigit())
            .foregroundStyle(.black)
            .frame(width: 22, height: 22)
            .background(selected ? Color.white : Color(uiColor: MarkDrawing.ink), in: Circle())
    }
}

/// One mark in a list: its number, time and kind, and note.
struct MarkRow: View {
    let mark: Mark
    var selected = false
    /// Which of the message's media it is on, when there are several.
    var media: Int? = nil

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            NumberBadge(number: mark.number, selected: selected)
            VStack(alignment: .leading, spacing: 2) {
                Text(
                    [media.map { "Item \($0)" }, mark.summary, mark.voice.map { "Spoken \(MarkFormat.duration(($0.duration ?? 0) * 1000))" }]
                        .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Text(mark.note.isEmpty ? (mark.voice == nil ? "No note" : "Spoken note") : mark.note)
                    .secondFont()
                    .foregroundStyle(mark.note.isEmpty ? .secondary : .primary)
                    .lineLimit(3)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
        .background(selected ? Color.white.opacity(0.08) : .clear)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("mark-row-\(mark.number)")
    }
}

struct StripThumb: View {
    @Environment(AppModel.self) private var model
    let item: MediaItem
    let image: UIImage?
    let count: Int
    let current: Bool
    @State private var poster: UIImage?

    private var glyph: some View {
        Image(systemName: item.blob.isVideo ? "video" : "photo").foregroundStyle(.secondary)
    }

    /// A sound: a waveform glyph and its name.
    private var audio: some View {
        VStack(spacing: 2) {
            Image(systemName: "waveform").font(.callout).foregroundStyle(.white)
            Text(item.blob.fileName ?? "Audio").font(.system(size: 10)).foregroundStyle(.secondary).lineLimit(2)
                .multilineTextAlignment(.center).truncationMode(.middle)
        }
        .padding(2)
    }

    var body: some View {
        Color(white: 0.15)
            .frame(width: 48, height: 48)
            .overlay {
                if item.blob.isAudioFile {
                    audio
                } else if let image = image ?? poster {
                    Image(uiImage: image).resizable().scaledToFill()
                } else if item.blob.isImage {
                    BlobLoader(blob: item.blob, thumbnail: Thumbnails.grid) { url, _ in
                        if let url, let image = Thumbnails.image(url, pixels: Thumbnails.grid) {
                            Image(uiImage: image).resizable().scaledToFill()
                        } else {
                            glyph
                        }
                    }
                } else {
                    glyph
                }
            }
            // A video's poster, from its kept copy once there is one.
            .task(id: item.id) {
                guard item.blob.isVideo, image == nil, poster == nil, !item.blob.isGone else { return }
                poster = await Posters.poster(item.blob, model: model)
            }
            .clipShape(RoundedRectangle(cornerRadius: 6))
            .overlay {
                RoundedRectangle(cornerRadius: 6).strokeBorder(current ? Color.white : .clear, lineWidth: 2)
            }
            .overlay(alignment: .topTrailing) {
                if count > 0 {
                    Text("\(count)")
                        .font(.caption.bold())
                        .foregroundStyle(.black)
                        .padding(.horizontal, 4)
                        .background(Color(uiColor: MarkDrawing.ink), in: Capsule())
                        .offset(x: 4, y: -4)
                }
            }
            .accessibilityLabel(item.blob.isAudioFile ? "Audio \(item.blob.fileName ?? "")" : item.blob.isVideo ? "Video" : "Photo")
            .accessibilityIdentifier("marks-item-\(item.id)")
    }
}

/// An audio file in the marks editor: its name, its waveform (or a plain
/// line until the file is on the device), the play head, and its marks' times.
struct AudioStage: View {
    let blob: Blob
    let peaks: [Float]?
    let time: Double
    let duration: Double
    let playing: Bool
    let marks: [Mark]
    let selected: String?

    var body: some View {
        VStack(spacing: 14) {
            Image(systemName: playing ? "waveform" : "waveform.circle").font(.largeTitle).foregroundStyle(.secondary)
            Text(blob.fileName ?? "Audio").font(.headline).foregroundStyle(.white).lineLimit(2).multilineTextAlignment(.center)
            Canvas { context, size in
                let mid = size.height / 2
                if let peaks, !peaks.isEmpty {
                    let step = size.width / CGFloat(peaks.count)
                    for (index, peak) in peaks.enumerated() {
                        let height = max(2, CGFloat(peak) * size.height)
                        let bar = CGRect(x: CGFloat(index) * step, y: mid - height / 2, width: max(1, step - 1), height: height)
                        context.fill(Path(bar), with: .color(.white.opacity(0.75)))
                    }
                } else {
                    context.fill(Path(CGRect(x: 0, y: mid - 1, width: size.width, height: 2)), with: .color(.white.opacity(0.4)))
                }
                guard duration > 0 else { return }
                for mark in marks {
                    let color = Color(uiColor: MarkDrawing.ink).opacity(mark.id == selected ? 1 : 0.7)
                    switch mark.time {
                    case .at(let ms):
                        let x = size.width * CGFloat(Double(ms) / 1000 / duration)
                        context.fill(Path(CGRect(x: x - 1.5, y: 0, width: 3, height: size.height)), with: .color(color))
                    case .segment(let start, let end):
                        let a = size.width * CGFloat(Double(start) / 1000 / duration)
                        let b = size.width * CGFloat(Double(end) / 1000 / duration)
                        context.fill(Path(CGRect(x: a, y: 0, width: max(2, b - a), height: size.height)), with: .color(color.opacity(0.35)))
                    case nil: break
                    }
                }
                let x = size.width * CGFloat(min(max(time / duration, 0), 1))
                context.fill(Path(CGRect(x: x - 1, y: 0, width: 2, height: size.height)), with: .color(.white))
            }
            .frame(height: 120)
            .padding(.horizontal, 16)
            .accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("marks-audio")
    }
}

/// What the owner is doing to a cue in the edit sheet.
struct CueEditing: Identifiable {
    enum Kind { case change, remove, add, note }
    let id = UUID()
    var video: String
    /// The video's length: an added cue starts within it.
    var durationMs: Int? = nil
    var kind: Kind
    var track: Subtitle
    /// The cue changed, removed, or noted; nil for an add.
    var cue: Cue?
    /// Where an added cue starts.
    var atMs: Int? = nil
    /// The mark being edited, if there is one.
    var mark: Mark? = nil
    var editing: String? { mark?.id }
}

/// One cue: its number, times, a frame at its start, and its words, with
/// the suggestion on it, highlighted while it plays.
struct CueRow: View {
    let cue: Cue
    let mark: Mark?
    let playing: Bool
    let asset: AVURLAsset?
    let video: String
    let selected: String?
    let go: () -> Void
    let edit: (CueEditing.Kind) -> Void
    let addHere: () -> Void
    @State private var thumb: UIImage?

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Button(action: go) {
                HStack(alignment: .top, spacing: 8) {
                    Text("\(cue.number)").font(.caption.monospacedDigit().bold()).frame(width: 22, alignment: .trailing)
                        .foregroundStyle(playing ? .black : .secondary)
                        .padding(.vertical, 2)
                        .background(playing ? Color(uiColor: MarkDrawing.ink) : .clear, in: RoundedRectangle(cornerRadius: 4))
                    Color(white: 0.15).frame(width: 48, height: 32)
                        .overlay { if let thumb { Image(uiImage: thumb).resizable().scaledToFill() } }
                        .clipShape(RoundedRectangle(cornerRadius: 4))
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(MarkFormat.time(cue.startMs))–\(MarkFormat.time(cue.endMs))").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        words
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Menu {
                Button { edit(.change) } label: { Label("Change", systemImage: "pencil") }
                Button(role: .destructive) { edit(.remove) } label: { Label("Remove", systemImage: "minus.circle") }
                Button { edit(.add) } label: { Label("Add after", systemImage: "plus") }
                Button(action: addHere) { Label("Add at play head", systemImage: "plus.viewfinder") }
                Button { edit(.note) } label: { Label("Note", systemImage: "text.bubble") }
            } label: {
                Image(systemName: mark == nil ? "ellipsis.circle" : "pencil.circle.fill")
                    .foregroundStyle(mark == nil ? Color.secondary : Color(uiColor: MarkDrawing.ink))
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Suggest a change to cue \(cue.number)")
            .accessibilityIdentifier("cue-menu-\(cue.number)")
        }
        .padding(.leading, 8)
        .padding(.vertical, 4)
        .background(playing ? Color.white.opacity(0.08) : mark?.id == selected && mark != nil ? Color.white.opacity(0.05) : .clear)
        .accessibilityIdentifier("cue-\(cue.number)")
        .task(id: "\(video)@\(cue.startMs) \(asset != nil)") {
            guard thumb == nil, let asset else { return }
            thumb = await Posters.frame(asset, at: Double(cue.startMs) / 1000, maxPixels: 120, exact: false)
        }
    }

    @ViewBuilder
    private var words: some View {
        switch mark?.cue?.edit {
        case .change?:
            Text(cue.text).font(.caption).strikethrough().foregroundStyle(.secondary)
            Text(mark?.cue?.suggest ?? "").secondFont().foregroundStyle(Color(uiColor: MarkDrawing.ink))
        case .remove?:
            Text(cue.text).secondFont().strikethrough().foregroundStyle(.secondary)
            Text("Remove").font(.caption.bold()).foregroundStyle(Color(uiColor: MarkDrawing.ink))
        default:
            Text(cue.text).secondFont()
        }
        if let mark, !mark.note.isEmpty {
            Label(mark.note, systemImage: "text.bubble").font(.caption).foregroundStyle(.secondary)
        } else if mark?.voice != nil {
            Label("Spoken note", systemImage: "mic").font(.caption).foregroundStyle(.secondary)
        }
    }
}

/// Change, remove, add, or note one cue: the suggested words, pre-filled
/// for a change, with a rough new length, and a typed note. A spoken note
/// goes on from the mark's row once saved.
struct CueEditSheet: View {
    @Environment(AppModel.self) private var model
    let editing: CueEditing
    let cues: [Cue]
    let done: (Mark?) -> Void
    let cancel: () -> Void
    @State private var text: String
    @State private var note: String

    init(editing: CueEditing, cues: [Cue], done: @escaping (Mark?) -> Void, cancel: @escaping () -> Void) {
        self.editing = editing
        self.cues = cues
        self.done = done
        self.cancel = cancel
        let start = Self.start(editing)
        _text = State(initialValue: start[0])
        _note = State(initialValue: start[1])
    }

    private var title: String {
        switch editing.kind {
        case .change: "Change cue \(editing.cue?.number ?? 0)"
        case .remove: "Remove cue \(editing.cue?.number ?? 0)"
        case .note: "Note on cue \(editing.cue?.number ?? 0)"
        case .add:
            if let cue = editing.cue { "New cue after \(cue.number)" } else { "New cue at \(MarkFormat.time(start))" }
        }
    }

    /// Where an added cue starts: at the play head, or where the cue it follows ends.
    private var start: Int { editing.atMs ?? editing.cue?.endMs ?? 0 }

    private var hint: CueLength.Hint? {
        switch editing.kind {
        case .change: editing.cue.flatMap { CueLength.hint($0, text: text) }
        case .add: CueLength.hint(added: text, track: cues)
        default: nil
        }
    }

    /// The mark this makes, nil for none.
    func mark(video: String) -> Mark? { Self.mark(editing, text: text, note: note, cues: cues) }

    /// What a cue edit makes: a change only when the words differ, a note
    /// alone when they don't but there is a note, nothing otherwise.
    static func mark(_ editing: CueEditing, text: String, note: String, cues: [Cue]) -> Mark? {
        let note = Mark.fitted(note)
        let spoken = editing.mark?.voice != nil
        let (video, track) = (editing.video, editing.track.id)
        switch editing.kind {
        case .change: return editing.cue.flatMap { CueMarks.mark(video: video, track: track, cue: $0, edit: .change, text: text, note: note, spoken: spoken) }
        case .remove: return editing.cue.flatMap { CueMarks.mark(video: video, track: track, cue: $0, edit: .remove, note: note) }
        case .note:
            // A note on a changed or removed cue sits beside that suggestion, never in its place.
            if var existing = editing.mark, existing.cue?.edit != nil {
                existing.note = note
                return existing
            }
            return editing.cue.flatMap { CueMarks.mark(video: video, track: track, cue: $0, edit: nil, note: note, spoken: spoken) }
        case .add:
            let start = editing.atMs ?? editing.cue?.endMs ?? 0
            return CueMarks.added(
                video: video, track: track, cues: cues, atMs: start, text: text, note: note,
                after: editing.cue?.number ?? editing.mark?.cue?.cue, durationMs: editing.durationMs)
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                if let cue = editing.cue, editing.kind != .add {
                    Section("\(editing.track.title) · \(MarkFormat.time(cue.startMs))–\(MarkFormat.time(cue.endMs))") {
                        Text(cue.text).foregroundStyle(editing.kind == .remove ? .secondary : .primary)
                            .strikethrough(editing.kind == .remove)
                            .accessibilityIdentifier("cue-current")
                    }
                }
                if editing.kind == .change || editing.kind == .add {
                    Section {
                        TextField("The words it should say", text: $text, axis: .vertical)
                            .lineLimit(1...8)
                            .accessibilityIdentifier("cue-text")
                    } header: {
                        Text("Suggested")
                    } footer: {
                        if let hint, !text.isEmpty {
                            Text(CueLength.text(hint) + (hint.long ? " · longer than the cue" : ""))
                                .foregroundStyle(hint.long ? Color.orange : Color.secondary)
                                .monospacedDigit()
                                .accessibilityIdentifier("cue-length")
                        }
                    }
                }
                Section("Note") {
                    TextField(editing.kind == .note ? "What should change here?" : "Optional", text: $note, axis: .vertical)
                        .lineLimit(1...4)
                        .accessibilityIdentifier("cue-note")
                }
                if editing.mark != nil {
                    Section {
                        Button("Remove suggestion", role: .destructive) { done(nil) }
                    }
                }
            }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel", action: cancel) }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { done(mark(video: editing.video)) }
                        .accessibilityIdentifier("cue-save")
                }
            }
        }
        .onAppear {
            if let kept = model.forms.take(draftName, as: [String].self) { (text, note) = (kept[0], kept[1]) }
        }
        .keepsDraft(draftName) { [text, note] == Self.start(editing) ? nil : [text, note] }
    }

    /// Its words and note as it opens.
    private static func start(_ editing: CueEditing) -> [String] {
        [editing.mark?.cue?.suggest ?? (editing.kind == .change ? editing.cue?.text ?? "" : ""), editing.mark?.note ?? ""]
    }

    private var draftName: String {
        "cue \(editing.video) \(editing.track.id) \(editing.kind) \(editing.cue?.number ?? editing.mark?.cue?.cue ?? 0) \(start)"
    }
}
