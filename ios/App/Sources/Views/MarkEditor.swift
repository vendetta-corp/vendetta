import AVFoundation
import VendettaKit
import SwiftUI
import UIKit

/// The owner's marks on one message's photos and videos: boxes and
/// highlights, each with a note, on photos and paused frames, and frames and
/// segments of videos. Leaving keeps a draft; Send replies to the message.
struct MarkEditor: View {
    @Environment(AppModel.self) var model
    @Environment(\.dismiss) var dismiss
    let items: [MediaItem]
    @State var current: String
    @State var draft: MarkDraft
    /// The pictures the draft sends, counted when its marks change, never per frame.
    @State private var pictureCount = 0
    @State var tool: MarkTool = .box
    @State var selected: String?
    @FocusState var writing: Bool
    @State var recorder = VoiceRecorder()
    @State var cancelRecording = false
    @State var recordingSlide: CGFloat = 0
    @State var composing = false
    @State var sending = false
    @State var problem: String?
    /// Video state, per video: its loaded asset and where the owner is in it.
    /// The video shown has a player for its asset; the others are let go.
    @State var videos: [String: VideoPlayback] = [:]
    @State var times: [String: Double]
    @State var pictures: [String: UIImage] = [:]
    @State var frameTask: Task<Void, Never>?
    /// While scrubbing, the nearest key frame, quick and approximate: shown
    /// apart from exact frames and never drawn on.
    @State var preview: (blob: String, image: UIImage)?
    @State var frameProblem: String?
    @State var pendingIn: Double?
    @State var scrubbing = false
    @State var strips: [String: [UIImage]] = [:]
    /// The track whose cues show, and the cue being edited.
    @State var track: String?
    @State var cueEditing: CueEditing?
    /// The marks list in place of a tracked video's cues.
    @State var showingMarks = false
    /// Audio files' waveforms, from their kept copies.
    @State var waves: [String: [Float]] = [:]
    /// Playing here: nothing is drawn on the moving picture; what places a mark pauses first.
    @State var player = EditorPlayer()

    static let noVoice = "Voice notes need transcription in Vendetta. Type the note instead."

    /// The draft's key: the run of messages the media came in.
    var message: String { items.first?.group ?? "" }

    /// What the marks reply to: the message of the first mark's media, so the
    /// message replied to carries a mark.
    var replyTo: String {
        draft.marks.first.flatMap { mark in items.first { $0.id == mark.blob }?.message } ?? items.first?.message ?? ""
    }

    init(items: [MediaItem], start: String, time: Double = 0, draft: MarkDraft? = nil) {
        self.items = items
        _current = State(initialValue: start)
        let message = items.first?.group ?? ""
        var initial = draft ?? MarkDraft(message: message, topic: items.first?.topic, blobs: items.map(\.id))
        initial.audio = items.filter(\.blob.isAudioFile).map(\.id)
        _draft = State(initialValue: initial)
        var times: [String: Double] = [:]
        for item in items where item.blob.isVideo || item.blob.isAudioFile { times[item.id] = item.id == start ? time : 0 }
        _times = State(initialValue: times)
    }

    var item: MediaItem? { items.first { $0.id == current } }
    var isVideo: Bool { item?.blob.isVideo == true }
    /// An agent's audio file: times and segments only, on its waveform.
    var isAudio: Bool { item?.blob.isAudioFile == true }
    /// A video or an audio file: marks have times.
    var isTimed: Bool { isVideo || isAudio }
    var time: Double {
        if player.playing, let playback { return playback.time }
        return times[current] ?? 0
    }
    var timeMs: Int { Int((time * 1000).rounded()) }
    var playback: VideoPlayback? { videos[current] }

    var frameSlop: Int { Int(1000 / (playback?.fps ?? 30) / 2) + 1 }

    /// The marks on the picture shown: the photo's, or those of this frame.
    private var shown: [Mark] {
        // Cue suggestions are words, with no place on the picture.
        draft.marks(on: current).filter { mark in
            guard mark.cue == nil else { return false }
            guard isTimed else { return true }
            guard let time = mark.time else { return false }
            return abs(time.frameMs - timeMs) <= frameSlop
        }
    }

    var aspect: Double {
        if let image = pictures[key] { return image.size.width / max(image.size.height, 1) }
        return item?.blob.aspectRatio ?? 16 / 9
    }

    /// The exact frame once there is one; while scrubbing or waiting for it, the approximate one.
    private var shownImage: UIImage? {
        if let exact = pictures[key], !scrubbing { return exact }
        if isVideo, let preview, preview.blob == current { return preview.image }
        return pictures[key]
    }

    /// A time the editor can show an exact frame at.
    func clamped(_ seconds: Double) -> Double {
        guard let playback else { return max(0, seconds) }
        return VideoFrames.clamp(seconds, duration: playback.duration, durationMs: playback.blob.durationMs, fps: playback.fps)
    }

    /// The picture's cache key: a photo, or a video at a frame.
    var key: String { isVideo ? "\(current)@\(timeMs)" : current }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if items.count > 1 { mediaStrip }
                if isAudio, let item {
                    AudioStage(
                        blob: item.blob, peaks: waves[item.id], time: time, duration: playback?.duration ?? 0,
                        playing: player.playing, marks: draft.marks(on: item.id), selected: selected)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                MarkCanvas(
                    image: shownImage,
                    aspect: aspect, marks: shown, selected: selected, tool: tool,
                    create: create, select: { selected = $0 },
                    change: { id, region in
                        guard var mark = draft.mark(id) else { return }
                        mark.region = region
                        draft.update(mark)
                        save()
                    }
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                // Marks go only on the exact frame.
                .allowsHitTesting(pictures[key] != nil)
                .overlay { if player.live, let playback { moving(playback) } }
                .overlay {
                    if isVideo, let item {
                        CaptionOverlay(video: item.blob, time: time).padding(.horizontal, 12).padding(.bottom, 12)
                    }
                }
                .overlay(alignment: .topLeading) {
                    if isVideo, let item, !item.blob.tracks.isEmpty {
                        CaptionMenu(video: item.blob) { on in
                            Image(systemName: on ? "captions.bubble.fill" : "captions.bubble")
                                .font(.footnote.weight(.semibold)).foregroundStyle(.white)
                                .frame(width: 32, height: 32).background(.black.opacity(0.55), in: Circle())
                                .frame(width: 44, height: 44).contentShape(Rectangle())
                        }
                        .padding(4)
                        .accessibilityIdentifier("marks-cc")
                    }
                }
                .overlay(alignment: .bottom) {
                    if let frameProblem, isVideo {
                        Label(frameProblem, systemImage: "exclamationmark.triangle")
                            .font(.footnote)
                            .padding(8)
                            .background(.black.opacity(0.7), in: Capsule())
                            .padding(8)
                    }
                }
                .overlay {
                    if !player.live, pictures[key] == nil, shownImage == nil || !scrubbing {
                        ProgressView().tint(.white)
                    }
                }
                }
                if composing {
                    SendPanel(
                        draft: $draft, pictureCount: pictureCount, sending: sending, problem: problem, recorder: recorder,
                        cancelling: $cancelRecording, slide: $recordingSlide, voice: model.listing.transcription,
                        voiceLeft: draft.voiceSecondsLeft(maxSeconds: model.voiceLimit),
                        recorded: { note in
                            keepReply(note)
                        },
                        discardVoice: {
                            if let old = draft.replyVoice { model.blobs.release(old.id) }
                            draft.replyVoice = nil
                            save()
                        }
                    ) {
                        Task { await send() }
                    }
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                } else {
                    if isTimed { videoControls }
                    tools
                    noteField
                    // A video with tracks: its cues come first.
                    if !tracks.isEmpty && !showingMarks { cuePanel } else { list }
                }
            }
            .background(Color.black)
            .navigationTitle("Marks")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") {
                        save()
                        dismiss()
                    }
                    .accessibilityIdentifier("marks-close")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(composing ? "Edit" : "Send") {
                        stopLive()
                        withAnimation(.snappy) { composing.toggle() }
                        selected = nil
                        writing = false
                    }
                    .disabled(draft.marks.isEmpty)
                        .accessibilityIdentifier("marks-send")
                }
            }
            .toolbarBackground(.visible, for: .navigationBar)
        }
        .preferredColorScheme(.dark)
        .task {
            if let saved = model.markDrafts[message] {
                draft = Self.restored(saved, items: items)
                // Its cue marks' tracks, wherever they are, so Send needn't wait for a visit.
                Task { for track in Self.tracksToLoad(draft, items: items, shown: []) { _ = await model.subtitles.load(track, model: model) } }
            }
            await load(current)
        }
        .task(id: current) {
            // The video's tracks, each loaded once.
            // The video's tracks, and those the draft's cue marks name on other videos, each once.
            for track in Self.tracksToLoad(draft, items: items, shown: tracks) { _ = await model.subtitles.load(track, model: model) }
        }
        .sheet(item: $cueEditing) { editing in
            CueEditSheet(editing: editing, cues: model.subtitles.cues[editing.track.id] ?? []) { mark in
                let kept = draft.setCue(mark, editing: editing.editing)
                save()
                selected = kept?.id
                cueEditing = nil
            } cancel: {
                cueEditing = nil
            }
            .presentationDetents([.medium, .large])
        }
        .onChange(of: draft.text) { save() }
        .asLinkCloses {
            guard recorder.active, let note = recorder.finish() else { return }
            if composing { keepReply(note) } else if let selected { setVoice(model.keepClip(note), on: selected) }
        }
        .onChange(of: draft.marks, initial: true) { _, _ in pictureCount = draft.pictures.count }
        .onChange(of: current) { old, id in
            stopLive(old)
            selected = nil
            pendingIn = nil
            Task { await load(id) }
        }
        .onChange(of: playback?.playing ?? false) { _, playing in
            // Played to the end: it stops there, on the last frame, ready to mark.
            if player.playing, !playing { pause() }
        }
        .onDisappear {
            stopLive()
            videos.values.forEach { $0.stop() }
        }
    }

    /// Keeps a spoken reply in place of the one before.
    private func keepReply(_ note: OutgoingAttachment) {
        if let old = draft.replyVoice { model.blobs.release(old.id) }
        draft.replyVoice = model.keepClip(note)
        save()
    }

    /// The tracks to load: the shown video's, and every track the draft's cue
    /// marks name, so a restored draft sends without visiting each video.
    static func tracksToLoad(_ draft: MarkDraft, items: [MediaItem], shown: [Subtitle]) -> [Subtitle] {
        var tracks = shown
        for mark in draft.marks {
            guard let id = mark.cue?.track, !tracks.contains(where: { $0.id == id }),
                let track = items.first(where: { $0.id == mark.blob })?.blob.tracks.first(where: { $0.id == id })
            else { continue }
            tracks.append(track)
        }
        return tracks
    }

    /// A saved draft brought up to the media shown now: their order, and which are sounds.
    static func restored(_ saved: MarkDraft, items: [MediaItem]) -> MarkDraft {
        var draft = saved
        draft.blobs = items.map(\.id)
        draft.audio = items.filter(\.blob.isAudioFile).map(\.id)
        return draft
    }
}
