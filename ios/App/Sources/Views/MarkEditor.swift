import AVFoundation
import VendettaKit
import SwiftUI
import UIKit

/// The owner's marks on one message's photos and videos: boxes and
/// highlights, each with a note, on photos and paused frames, and frames and
/// segments of videos. Leaving keeps a draft; Send replies to the message.
struct MarkEditor: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let items: [MediaItem]
    @State private var current: String
    @State private var draft: MarkDraft
    @State private var tool: MarkTool = .box
    @State private var selected: String?
    @FocusState private var writing: Bool
    @State private var recorder = VoiceRecorder()
    @State private var cancelRecording = false
    @State private var recordingSlide: CGFloat = 0
    @State private var composing = false
    @State private var sending = false
    @State private var problem: String?
    /// Video state, per video: its loaded asset and where the owner is in it.
    /// The video shown has a player for its asset; the others are let go.
    @State private var videos: [String: VideoPlayback] = [:]
    @State private var times: [String: Double]
    @State private var pictures: [String: UIImage] = [:]
    @State private var frameTask: Task<Void, Never>?
    /// While scrubbing, the nearest key frame, quick and approximate: shown
    /// apart from exact frames and never drawn on.
    @State private var preview: (blob: String, image: UIImage)?
    @State private var frameProblem: String?
    @State private var pendingIn: Double?
    @State private var scrubbing = false
    @State private var strips: [String: [UIImage]] = [:]
    /// The track whose cues show, and the cue being edited.
    @State private var track: String?
    @State private var cueEditing: CueEditing?
    /// The marks list in place of a tracked video's cues.
    @State private var showingMarks = false
    /// Audio files' waveforms, from their kept copies.
    @State private var waves: [String: [Float]] = [:]
    /// Playing here: nothing is drawn on the moving picture; what places a mark pauses first.
    @State private var player = EditorPlayer()

    /// The draft's key: the run of messages the media came in.
    private var message: String { items.first?.group ?? "" }

    /// What the marks reply to: the message of the first mark's media, so the
    /// message replied to carries a mark.
    private var replyTo: String {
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

    private var item: MediaItem? { items.first { $0.id == current } }
    private var isVideo: Bool { item?.blob.isVideo == true }
    /// An agent's audio file: times and segments only, on its waveform.
    private var isAudio: Bool { item?.blob.isAudioFile == true }
    /// A video or an audio file: marks have times.
    private var isTimed: Bool { isVideo || isAudio }
    private var time: Double {
        if player.playing, let playback { return playback.time }
        return times[current] ?? 0
    }
    private var timeMs: Int { Int((time * 1000).rounded()) }
    private var playback: VideoPlayback? { videos[current] }

    private var frameSlop: Int { Int(1000 / (playback?.fps ?? 30) / 2) + 1 }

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

    private var aspect: Double {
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
    private func clamped(_ seconds: Double) -> Double {
        guard let playback else { return max(0, seconds) }
        return VideoFrames.clamp(seconds, duration: playback.duration, durationMs: playback.blob.durationMs, fps: playback.fps)
    }

    /// The picture's cache key: a photo, or a video at a frame.
    private var key: String { isVideo ? "\(current)@\(timeMs)" : current }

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
                        draft: $draft, sending: sending, problem: problem, recorder: recorder,
                        cancelling: $cancelRecording, slide: $recordingSlide, voice: model.listing.transcription,
                        voiceLeft: draft.voiceSecondsLeft(maxSeconds: model.voiceLimit),
                        recorded: { note in
                            if let old = draft.replyVoice { model.blobs.release(old.id) }
                            draft.replyVoice = model.keepClip(note)
                            save()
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

    // MARK: Parts

    /// The shown video's subtitle tracks still kept.
    private var tracks: [Subtitle] { isVideo ? item?.blob.tracks ?? [] : [] }
    private var currentTrack: Subtitle? { tracks.first { $0.id == track } ?? tracks.first }

    /// The track switch and its cues: tap one to go to it; each can be
    /// changed, removed, followed by a new cue, or noted.
    @ViewBuilder
    private var cuePanel: some View {
        if let item, let track = currentTrack {
            VStack(spacing: 0) {
                if tracks.count > 1 {
                    Picker("Track", selection: Binding(get: { track.id }, set: { self.track = $0 })) {
                        ForEach(tracks) { Text($0.title).tag($0.id) }
                    }
                    .pickerStyle(.segmented)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 6)
                    .accessibilityIdentifier("cue-track")
                } else {
                    Text(track.title).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.bottom, 4)
                }
                if let cues = model.subtitles.cues[track.id] {
                    cueList(item.blob, track: track, cues: cues)
                } else {
                    ProgressView().frame(height: 120)
                }
            }
        }
    }

    private func cueList(_ video: Blob, track: Subtitle, cues: [Cue]) -> some View {
        let showing = player.playing ? Set(WebVTT.showing(cues, at: timeMs).map(\.number)) : []
        let adds = draft.marks.filter { $0.blob == video.id && $0.cue?.track == track.id && $0.cue?.edit == .add }
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(adds.filter { $0.cue?.cue == 0 }) { added($0, track: track, cues: cues) }
                    ForEach(cues, id: \.number) { cue in
                        CueRow(
                            cue: cue, mark: draft.cueMark(video: video.id, track: track.id, cue: cue.number), playing: showing.contains(cue.number),
                            asset: playback?.asset, video: video.id, selected: selected,
                            go: { onFrame { go(to: cue) } },
                            edit: { kind in cueEditing = CueEditing(video: video.id, durationMs: video.durationMs, kind: kind, track: track, cue: cue, mark: kind == .add ? nil : draft.cueMark(video: video.id, track: track.id, cue: cue.number)) },
                            addHere: {
                                stopLive()
                                cueEditing = CueEditing(video: video.id, durationMs: video.durationMs, kind: .add, track: track, cue: nil, atMs: timeMs)
                            })
                        .id(cue.number)
                        ForEach(adds.filter { $0.cue?.cue == cue.number }) { added($0, track: track, cues: cues) }
                        Divider().padding(.leading, 44)
                    }
                }
            }
            .frame(height: 230)
            .background(Color(white: 0.08))
            .onChange(of: showing) { _, now in
                if let first = now.min() { withAnimation { proxy.scrollTo(first) } }
            }
        }
    }

    /// A suggested new cue, under the cue it follows.
    private func added(_ mark: Mark, track: Subtitle, cues: [Cue]) -> some View {
        Button {
            cueEditing = CueEditing(video: mark.blob, kind: .add, track: track, cue: nil, atMs: mark.time?.frameMs, mark: mark)
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                NumberBadge(number: mark.number, selected: mark.id == selected)
                VStack(alignment: .leading, spacing: 2) {
                    Text("New cue at \(MarkFormat.time(mark.time?.frameMs ?? 0))").font(.caption2).foregroundStyle(.secondary)
                    Text(mark.cue?.suggest ?? "").font(.subheadline).foregroundStyle(Color(uiColor: MarkDrawing.ink))
                }
                Spacer()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("cue-add-\(mark.number)")
    }

    private func go(to cue: Cue) {
        stopLive()
        times[current] = clamped(Double(cue.startMs) / 1000)
        showFrame(exact: true)
    }

    private var mediaStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(items) { item in
                    StripThumb(item: item, image: thumb(item), count: draft.marks(on: item.id).count, current: item.id == current)
                        .onTapGesture { current = item.id }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
        .frame(height: 64)
        .background(Color(white: 0.08))
    }

    private func thumb(_ item: MediaItem) -> UIImage? {
        if item.blob.isVideo { return Posters.cached(item.id) }
        return pictures[item.id]
    }

    /// The editor's player while it plays: a touch pauses it on the frame shown.
    private func moving(_ playback: VideoPlayback) -> some View {
        ZStack(alignment: .topTrailing) {
            PlayerSurface(player: playback.player, aspect: aspect)
                .contentShape(Rectangle())
                .gesture(DragGesture(minimumDistance: 0).onChanged { _ in pause() })
                .accessibilityElement()
                .accessibilityLabel("Playing video")
                .accessibilityHint("Pauses on this frame to mark it")
                .accessibilityAddTraits(.isButton)
                .accessibilityAction { pause() }
                .accessibilityIdentifier("marks-playing")
            // As the chat's player: sound on, and a way to turn it off.
            TileButton(symbol: player.soundOff ? "speaker.slash.fill" : "speaker.wave.2.fill", label: player.soundOff ? "Unmute" : "Mute") {
                player.toggleSound(playback)
            }
            .padding(6)
            .accessibilityIdentifier("marks-mute")
        }
    }

    /// Play and pause, large and apart from the frame buttons.
    private var playButton: some View {
        let playing = player.playing
        return Button {
            playing ? pause() : play()
        } label: {
            Image(systemName: playing ? "pause.fill" : "play.fill")
                .font(.title2)
                .foregroundStyle(.black)
                .frame(width: 52, height: 52)
                .background(.white, in: Circle())
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(playback?.asset == nil)
        .opacity(playback?.asset == nil ? 0.4 : 1)
        .accessibilityLabel(playing ? "Pause" : "Play")
        .accessibilityIdentifier("marks-play")
    }

    private var videoControls: some View {
        VStack(spacing: 6) {
            HStack(spacing: 12) {
            playButton
            Scrubber(
                duration: playback?.duration ?? 0, time: time, frames: strips[current] ?? [], markers: markers,
                pendingStart: pendingIn,
                began: {
                    stopLive()
                    scrubbing = true
                },
                moved: { seconds in
                    times[current] = clamped(seconds)
                    showFrame(exact: false)
                },
                ended: { seconds in
                    stopLive()
                    scrubbing = false
                    times[current] = clamped(seconds)
                    showFrame(exact: true)
                },
                tapped: { marker in
                    stopLive()
                    selected = marker.id
                    times[current] = clamped(marker.start)
                    showFrame(exact: true)
                    Haptics.select()
                }
            )
            .frame(height: ScrubberView.stripHeight + 22)
            }
            HStack(spacing: 4) {
                RepeatButton(symbol: "backward.frame.fill", label: "Previous frame") { onFrame { step(-1) } }
                    .accessibilityIdentifier("marks-back")
                Text(MarkFormat.time(timeMs))
                    .font(.subheadline.monospacedDigit())
                    .frame(minWidth: 64)
                    .accessibilityIdentifier("marks-time")
                RepeatButton(symbol: "forward.frame.fill", label: "Next frame") { onFrame { step(1) } }
                    .accessibilityIdentifier("marks-forward")
                Spacer()
                Button {
                    onFrame { addFrameMark() }
                } label: {
                    Label(isAudio ? "Time" : "Frame", systemImage: "plus.square.on.square")
                }
                .accessibilityIdentifier("marks-frame")
                if let pendingIn {
                    Button {
                        onFrame { addSegment(from: pendingIn) }
                    } label: {
                        Label("Out", systemImage: "arrow.right.to.line")
                    }
                    .accessibilityIdentifier("marks-out")
                    Button {
                        self.pendingIn = nil
                    } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                    }
                    .accessibilityLabel("Cancel segment")
                } else {
                    Button {
                        onFrame {
                            pendingIn = time
                            Haptics.select()
                        }
                    } label: {
                        Label("In", systemImage: "arrow.left.to.line")
                    }
                    .accessibilityIdentifier("marks-in")
                }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .labelStyle(.titleOnly)
            if let id = selected, let mark = draft.mark(id), case .segment(let start, let end) = mark.time {
                HStack {
                    Text("Segment \(mark.number): \(MarkFormat.time(start))–\(MarkFormat.time(end))")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("In Here") { onFrame { setSegment(id, start: timeMs, end: end) } }
                    Button("Out Here") { onFrame { setSegment(id, start: start, end: timeMs) } }
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
        }
        .padding(.horizontal, 12)
        .padding(.top, 8)
        .foregroundStyle(.white)
    }

    private var markers: [ScrubberMarker] {
        draft.marks(on: current).compactMap { mark in
            switch mark.time {
            case .at(let ms): ScrubberMarker(id: mark.id, number: mark.number, start: Double(ms) / 1000, selected: mark.id == selected)
            case .segment(let start, let end):
                ScrubberMarker(id: mark.id, number: mark.number, start: Double(start) / 1000, end: Double(end) / 1000, selected: mark.id == selected)
            case nil: nil
            }
        }
    }

    private var tools: some View {
        HStack(spacing: 10) {
            // A sound has no picture to draw on.
            if isAudio {
                Spacer()
            } else {
                Picker("Tool", selection: $tool) {
                    ForEach(MarkTool.allCases) { tool in
                        Label(tool.label, systemImage: tool.symbol).tag(tool)
                    }
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("marks-tool")
            }
            if !tracks.isEmpty {
                Button(showingMarks ? "Cues" : "Marks") { showingMarks.toggle() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .accessibilityIdentifier("marks-cues-toggle")
            }
            if let selected, draft.mark(selected) != nil {
                Button(role: .destructive) {
                    remove(selected)
                } label: {
                    Image(systemName: "trash")
                }
                .accessibilityLabel("Delete mark")
                .accessibilityIdentifier("marks-delete")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    /// As tall as its rows, up to a few, so the picture keeps the room.
    private var listHeight: CGFloat {
        draft.marks.isEmpty ? 52 : min(CGFloat(draft.marks.count) * 66, isVideo ? 132 : 198)
    }

    /// The selected mark's note, written under the picture so its place stays in view.
    @ViewBuilder
    private var noteField: some View {
        if let id = selected, let mark = draft.mark(id) {
            HStack(alignment: .bottom, spacing: 10) {
                NumberBadge(number: mark.number, selected: true)
                    .padding(.bottom, 6)
                if recorder.active {
                    RecordingBar(recorder: recorder, cancelling: cancelRecording, slide: recordingSlide) {
                        _ = recorder.finish(cancel: true)
                        Haptics.select()
                    }
                } else {
                VStack(alignment: .leading, spacing: 6) {
                if let clip = mark.voice {
                    HStack(spacing: 8) {
                        AudioBubble(blob: clip, owner: false)
                        Button(role: .destructive) { setVoice(nil, on: id) } label: { Image(systemName: "trash") }
                            .accessibilityLabel("Delete recording")
                            .accessibilityIdentifier("note-voice-delete")
                    }
                }
                TextField(
                    "Note for mark \(mark.number): what should change here?",
                    text: Binding(
                        get: { draft.mark(id)?.note ?? "" },
                        set: { value in
                            guard var mark = draft.mark(id) else { return }
                            mark.note = Mark.fitted(value)
                            draft.update(mark)
                            save()
                        }),
                    axis: .vertical
                )
                .lineLimit(1...4)
                .focused($writing)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("note-field")
                }
                }
                if writing {
                    Button("Done") { writing = false }
                        .accessibilityIdentifier("note-done")
                        .padding(.bottom, 6)
                }
                // Its time is what the send's other recordings leave.
                micButton(limit: draft.voiceSecondsLeft(maxSeconds: model.voiceLimit, replacing: mark.voice)) { note in
                    setVoice(model.keepClip(note), on: id)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
        } else {
            Text(draft.marks.isEmpty ? " " : "Select a mark to write its note.")
                .font(.footnote)
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
        }
    }

    /// Hold to speak a note, as in the message box; dimmed where Vendetta can't transcribe.
    @ViewBuilder
    private func micButton(limit: Int, _ recorded: @escaping (OutgoingAttachment) -> Void) -> some View {
        if model.listing.transcription {
            VoiceButton(recorder: recorder, cancelling: $cancelRecording, slide: $recordingSlide, limit: limit, send: recorded)
                .accessibilityIdentifier("note-voice")
        } else {
            Button {
                model.toast = AppModel.Toast(text: Self.noVoice)
            } label: {
                Image(systemName: "mic.slash")
                    .font(.title3)
                    .foregroundStyle(.secondary)
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Voice notes unavailable")
            .accessibilityHint(Self.noVoice)
        }
    }

    static let noVoice = "Voice notes need transcription in Vendetta. Type the note instead."

    private func setVoice(_ clip: Blob?, on id: String) {
        guard var mark = draft.mark(id) else { return }
        if let old = mark.voice { model.blobs.release(old.id) }
        mark.voice = clip
        draft.update(mark)
        save()
    }

    private func edit(_ mark: Mark) {
        selected = mark.id
        writing = true
    }

    private var list: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if draft.marks.isEmpty {
                        Text(
                            isAudio
                                ? "Add a time, or an In and Out segment, then its note."
                                : isVideo ? "Draw on the frame, or add a frame or an In and Out segment." : "Draw a box or a highlight on the photo.")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .padding(16)
                    }
                    ForEach(draft.marks) { mark in
                        MarkRow(mark: mark, selected: mark.id == selected, media: items.count > 1 ? index(of: mark.blob) : nil)
                            .id(mark.id)
                            .contentShape(Rectangle())
                            .onTapGesture { onFrame { jump(to: mark) } }
                            .contextMenu {
                                Button { edit(mark) } label: { Label("Edit Note", systemImage: "text.bubble") }
                                Button(role: .destructive) { remove(mark.id) } label: { Label("Delete", systemImage: "trash") }
                            }
                        Divider().padding(.leading, 48)
                    }
                }
            }
            .frame(height: listHeight)
            .background(Color(white: 0.08))
            .onChange(of: selected) { _, id in
                if let id { withAnimation { proxy.scrollTo(id) } }
            }
        }
    }

    private func index(of blob: String) -> Int? { items.firstIndex { $0.id == blob }.map { $0 + 1 } }

    // MARK: Actions

    private func save() { model.setMarkDraft(draft, for: message) }

    private func create(_ region: MarkRegion) {
        var mark: Mark
        if isVideo {
            // A region on a frame its selected frame or segment mark has none for joins it.
            if let id = selected, var existing = draft.mark(id), existing.blob == current, existing.region == nil,
                let time = existing.time, abs(time.frameMs - timeMs) <= frameSlop
            {
                existing.region = region
                draft.update(existing)
                save()
                Haptics.select()
                return
            }
            mark = Mark(blob: current, time: .at(timeMs), region: region)
        } else {
            mark = Mark(blob: current, region: region)
        }
        mark = draft.add(mark)
        selected = mark.id
        save()
        Haptics.select()
        writing = true
    }

    private func addFrameMark() {
        guard draft.marks.count < MarkDraft.maxMarks else { return problemToast("At most \(MarkDraft.maxMarks) marks.") }
        let mark = draft.add(Mark(blob: current, time: .at(timeMs)))
        selected = mark.id
        save()
        Haptics.select()
        writing = true
    }

    private func addSegment(from start: Double) {
        let (a, b) = (Int((min(start, time) * 1000).rounded()), Int((max(start, time) * 1000).rounded()))
        pendingIn = nil
        guard b > a else { return problemToast("Move to another time to end the segment.") }
        let mark = draft.add(Mark(blob: current, time: .segment(start: a, end: b)))
        selected = mark.id
        save()
        Haptics.select()
        writing = true
    }

    private func setSegment(_ id: String, start: Int, end: Int) {
        guard var mark = draft.mark(id) else { return }
        guard end > start else { return problemToast("A segment must end after it starts.") }
        mark.time = .segment(start: start, end: end)
        draft.update(mark)
        save()
    }

    private func remove(_ id: String) {
        draft.remove(id)
        if selected == id { selected = nil }
        save()
    }

    private func problemToast(_ text: String) {
        model.toast = AppModel.Toast(text: text, isError: true)
        Haptics.error()
    }

    private func jump(to mark: Mark) {
        selected = mark.id
        if mark.blob != current { current = mark.blob }
        if let time = mark.time {
            times[mark.blob] = clamped(Double(time.frameMs) / 1000)
            if mark.blob == current { showFrame(exact: true) }
        }
    }

    private func step(_ frames: Int) {
        guard let playback else { return }
        // Land halfway through the next frame, so frames stay apart and each reads as itself,
        // and never past the last readable one; a sound steps by tenths.
        let rate = isAudio ? 10 : playback.fps
        let next = VideoFrames.middle(of: VideoFrames.index(at: time, fps: rate) + frames, fps: rate)
        times[current] = clamped(next)
        showFrame(exact: true)
    }

    // MARK: Playing

    /// Plays from where the owner stands; from the start once on the last frame.
    private func play() {
        guard let playback else { return }
        if player.play(playback, from: time) {
            writing = false
            frameTask?.cancel()
        }
    }

    /// Pauses on the frame shown and reads it exactly, the picture marks go on.
    private func pause() { Task { await settle() } }

    private func settle() async {
        guard let playback else { return }
        let blob = current
        let audio = isAudio
        await player.pause(playback) { at in
            times[blob] = at
            guard !audio else { return }
            showFrame(exact: true)
            await frameTask?.value
        }
    }

    /// Pauses at once where it stands, for what moves the time itself.
    private func stopLive(_ id: String? = nil) {
        let id = id ?? current
        if let at = player.stop(videos[id]) { times[id] = at }
    }

    /// What places or edits a mark at the time shown: while playing, it pauses
    /// first and waits for the exact frame, so the mark lands on the picture seen.
    private func onFrame(_ action: @escaping () -> Void) {
        guard player.live else { return action() }
        let id = current
        Task {
            await settle()
            guard current == id else { return }
            action()
        }
    }

    // MARK: Pictures

    private func load(_ id: String) async {
        guard let item = items.first(where: { $0.id == id }) else { return }
        if item.blob.isVideo || item.blob.isAudioFile {
            // Only the video or sound shown keeps a player.
            for (other, player) in videos where other != id {
                player.stop()
                videos[other] = nil
            }
            // Silent while only its frames are read; Play turns the sound on, as in the chat.
            let playback = videos[id] ?? VideoPlayback(blob: item.blob, muted: true)
            videos[id] = playback
            // Its frames need only the asset; the player gets its item on Play.
            await playback.start(model: model, at: times[id] ?? 0, item: false)
            if id == current { times[id] = clamped(times[id] ?? 0) }
            if item.blob.isAudioFile {
                // Its waveform from the kept copy; a plain timeline until there is one.
                if waves[id] == nil, let peaks = await SoundPeaks.waveform(item.blob, model: model) {
                    waves[id] = peaks
                    strips[id] = SoundPeaks.slices(peaks, count: 12)
                }
                return
            }
            showFrame(exact: true)
            if strips[id] == nil, let asset = playback.asset {
                strips[id] = await Posters.strip(id, asset: asset, duration: playback.duration, count: 12)
            }
        } else if pictures[id] == nil {
            guard let url = await model.blobURL(id) else { return }
            let path = url.path
            let image = await Task.detached(priority: .userInitiated) { UIImage(contentsOfFile: path)?.preparingForDisplay() }.value
            pictures[id] = image
        }
    }

    private func showFrame(exact: Bool) {
        guard isVideo, let playback, let asset = playback.asset else { return }
        let key = self.key
        let blob = current
        let seconds = time
        frameTask?.cancel()
        // An exact frame already read is shown as it is.
        if exact, pictures[key] != nil { return }
        frameTask = Task {
            if !exact {
                guard let image = await Posters.frame(asset, at: seconds, maxPixels: 640, exact: false), !Task.isCancelled else { return }
                preview = (blob, image)
                return
            }
            guard let (image, at) = await Posters.exactFrame(asset, at: seconds, fps: playback.fps, maxPixels: 2048) else {
                if !Task.isCancelled { frameProblem = "This frame can't be read. Step back a frame." }
                return
            }
            guard !Task.isCancelled else { return }
            frameProblem = nil
            // A frame read just before the one asked is where the editor stands.
            if at != seconds, times[blob] == seconds { times[blob] = at }
            let shownKey = "\(blob)@\(Int((at * 1000).rounded()))"
            // Few frames stay in memory: the one shown and those marked.
            let keep = Set(draft.marks.compactMap { mark in mark.time.map { "\(mark.blob)@\($0.frameMs)" } })
            pictures = pictures.filter { !$0.key.contains("@") || keep.contains($0.key) || $0.key == key || $0.key == shownKey }
            pictures[shownKey] = image
        }
    }

    // MARK: Sending

    private func send() async {
        let cues = CueMarks.table(items.map(\.blob), loaded: model.subtitles.cues)
        if let problem = draft.problem(media: items.map(\.blob), cues: cues) ?? draft.voiceProblem(maxSeconds: model.voiceLimit) {
            self.problem = problem
            Haptics.error()
            return
        }
        sending = true
        defer { sending = false }
        var attachments: [(attachment: OutgoingAttachment, numbers: [Int])] = []
        for picture in draft.pictures {
            guard let base = await baseImage(picture) else {
                let numbers = picture.numbers.map(String.init).joined(separator: ", ")
                problem = "The picture for mark \(numbers) can't be read. Try again, or move that mark to another frame."
                return
            }
            let marks = draft.marks.filter { picture.numbers.contains($0.number) }
            do {
                attachments.append((try MarkDrawing.attachment(base, marks: marks), picture.numbers))
            } catch {
                problem = "A marked picture couldn't be made."
                return
            }
        }
        var marked: [Blob] = []
        for mark in draft.marks where !marked.contains(where: { $0.id == mark.blob }) {
            if let blob = items.first(where: { $0.id == mark.blob })?.blob { marked.append(blob) }
        }
        // The draft and its recordings stay until the agent accepts the send.
        save()
        let send = MarkSend(
            draft: message, topic: draft.topic, replyTo: replyTo, text: draft.text, marks: draft.marks, marked: marked,
            replyVoice: draft.replyVoice)
        guard model.postMarks(send, pictures: attachments) else {
            problem = "A recording is no longer on this iPhone. Record it again."
            return
        }
        composing = false
        dismiss()
    }

    private func baseImage(_ picture: MarkPicture) async -> UIImage? {
        guard let blob = items.first(where: { $0.id == picture.blob })?.blob else { return nil }
        if blob.isVideo {
            // A video not shown gets a player just for its frame.
            let playback = videos[blob.id] ?? VideoPlayback(blob: blob, muted: true)
            await playback.start(model: model, item: false)
            defer { if videos[blob.id] !== playback { playback.stop() } }
            guard let asset = playback.asset else { return nil }
            return await Posters.exactFrame(asset, at: Double(picture.timeMs ?? 0) / 1000, fps: playback.fps, maxPixels: 2048)?.image
        }
        if let image = pictures[blob.id] { return image }
        guard let url = await model.blobURL(blob.id) else { return nil }
        return UIImage(contentsOfFile: url.path)
    }
}

/// Under the picture, ready to send: what goes, optional words or a spoken reply, and Send.
struct SendPanel: View {
    @Binding var draft: MarkDraft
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
            let pictures = draft.pictures.count
            let spoken = draft.marks.filter { $0.voice != nil }.count
            Text(
                [
                    "\(draft.marks.count == 1 ? "1 mark" : "\(draft.marks.count) marks")\(pictures > 0 ? " on \(pictures == 1 ? "1 picture" : "\(pictures) pictures")" : "")",
                    spoken > 0 ? "\(spoken) spoken" : nil,
                ].compactMap { $0 }.joined(separator: " · ")
            )
            .font(.subheadline)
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
                    .font(.subheadline)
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

private struct StripThumb: View {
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
            Text(item.blob.fileName ?? "Audio").font(.system(size: 8)).foregroundStyle(.secondary).lineLimit(2)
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
                        .font(.caption2.bold())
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
private struct AudioStage: View {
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
private struct CueRow: View {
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
                        Text("\(MarkFormat.time(cue.startMs))–\(MarkFormat.time(cue.endMs))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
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
                Button { edit(.add) } label: { Label("Add After", systemImage: "plus") }
                Button(action: addHere) { Label("Add at Play Head", systemImage: "plus.viewfinder") }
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
            Text(mark?.cue?.suggest ?? "").font(.subheadline).foregroundStyle(Color(uiColor: MarkDrawing.ink))
        case .remove?:
            Text(cue.text).font(.subheadline).strikethrough().foregroundStyle(.secondary)
            Text("Remove").font(.caption2.bold()).foregroundStyle(Color(uiColor: MarkDrawing.ink))
        default:
            Text(cue.text).font(.subheadline)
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
        _text = State(initialValue: editing.mark?.cue?.suggest ?? (editing.kind == .change ? editing.cue?.text ?? "" : ""))
        _note = State(initialValue: editing.mark?.note ?? "")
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
                        Button("Remove Suggestion", role: .destructive) { done(nil) }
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
    }

}
