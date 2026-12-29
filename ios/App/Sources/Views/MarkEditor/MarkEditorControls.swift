import AVFoundation
import SwiftUI
import UIKit
import VendettaKit

// MARK: Parts

extension MarkEditor {
    /// The shown video's subtitle tracks still kept.
    var tracks: [Subtitle] { isVideo ? item?.blob.tracks ?? [] : [] }
    private var currentTrack: Subtitle? { tracks.first { $0.id == track } ?? tracks.first }

    /// The track switch and its cues: tap one to go to it; each can be
    /// changed, removed, followed by a new cue, or noted.
    @ViewBuilder
    var cuePanel: some View {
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
        let spans = model.subtitles.captions[track.id] ?? []
        let showing = player.playing ? Set((spans.at(timeMs)?.numbers ?? []).map(Int.init)) : []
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
                    Text("New cue at \(MarkFormat.time(mark.time?.frameMs ?? 0))").font(.caption).foregroundStyle(.secondary)
                    Text(mark.cue?.suggest ?? "").secondFont().foregroundStyle(Color(uiColor: MarkDrawing.ink))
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

    var mediaStrip: some View {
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
    func moving(_ playback: VideoPlayback) -> some View {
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

    var videoControls: some View {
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
                    .secondFont().monospacedDigit()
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
                    Button("In here") { onFrame { setSegment(id, start: timeMs, end: end) } }
                    Button("Out here") { onFrame { setSegment(id, start: start, end: timeMs) } }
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

    var tools: some View {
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
    var noteField: some View {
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
            let reason = model.listing.transcriptionAway ?? Self.noVoice
            Button {
                model.toast = AppModel.Toast(text: reason, isError: model.listing.transcriptionAway != nil)
            } label: {
                Image(systemName: "mic.slash")
                    .font(.title3)
                    .foregroundStyle(.secondary)
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Voice notes unavailable")
            .accessibilityHint(reason)
        }
    }

    func setVoice(_ clip: Blob?, on id: String) {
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

    var list: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if draft.marks.isEmpty {
                        Text(
                            isAudio
                                ? "Add a time, or an In and Out segment, then its note."
                                : isVideo ? "Draw on the frame, or add a frame or an In and Out segment." : "Draw a box or a highlight on the photo.")
                            .secondFont()
                            .foregroundStyle(.secondary)
                            .padding(16)
                    }
                    ForEach(draft.marks) { mark in
                        MarkRow(mark: mark, selected: mark.id == selected, media: items.count > 1 ? index(of: mark.blob) : nil)
                            .id(mark.id)
                            .contentShape(Rectangle())
                            .onTapGesture { onFrame { jump(to: mark) } }
                            .contextMenu {
                                Button { edit(mark) } label: { Label("Edit note", systemImage: "text.bubble") }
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
}
