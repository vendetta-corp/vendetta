import AVFoundation
import MuxscopeKit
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
    @State private var noting: NoteTarget?
    @State private var composing = false
    @State private var sending = false
    @State private var problem: String?
    /// Video state, per video: its loaded asset and where the owner is in it.
    @State private var videos: [String: VideoPlayback]
    @State private var times: [String: Double]
    @State private var pictures: [String: UIImage] = [:]
    @State private var frameTask: Task<Void, Never>?
    @State private var pendingIn: Double?
    @State private var scrubbing = false
    @State private var strips: [String: [UIImage]] = [:]

    private var message: String { items.first?.message ?? "" }

    init(items: [MediaItem], start: String, time: Double = 0, draft: MarkDraft? = nil) {
        self.items = items
        _current = State(initialValue: start)
        let message = items.first?.message ?? ""
        _draft = State(initialValue: draft ?? MarkDraft(message: message, topic: items.first?.topic, blobs: items.map(\.id)))
        var videos: [String: VideoPlayback] = [:]
        var times: [String: Double] = [:]
        for item in items where item.blob.isVideo {
            videos[item.id] = VideoPlayback(blob: item.blob, muted: true)
            times[item.id] = item.id == start ? time : 0
        }
        _videos = State(initialValue: videos)
        _times = State(initialValue: times)
    }

    private var item: MediaItem? { items.first { $0.id == current } }
    private var isVideo: Bool { item?.blob.isVideo == true }
    private var time: Double { times[current] ?? 0 }
    private var timeMs: Int { Int((time * 1000).rounded()) }
    private var playback: VideoPlayback? { videos[current] }

    private var frameSlop: Int { Int(1000 / (playback?.fps ?? 30) / 2) + 1 }

    /// The marks on the picture shown: the photo's, or those of this frame.
    private var shown: [Mark] {
        draft.marks(on: current).filter { mark in
            guard isVideo else { return true }
            guard let time = mark.time else { return false }
            return abs(time.frameMs - timeMs) <= frameSlop
        }
    }

    private var aspect: Double {
        if let image = pictures[key] { return image.size.width / max(image.size.height, 1) }
        return item?.blob.aspectRatio ?? 16 / 9
    }

    /// The picture's cache key: a photo, or a video at a frame.
    private var key: String { isVideo ? "\(current)@\(timeMs)" : current }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if items.count > 1 { mediaStrip }
                MarkCanvas(
                    image: pictures[key] ?? (isVideo ? pictures.first { $0.key.hasPrefix(current + "@") }?.value : nil),
                    aspect: aspect, marks: shown, selected: selected, tool: tool,
                    create: create, select: { selected = $0 },
                    change: { id, region in
                        guard var mark = draft.mark(id) else { return }
                        mark.region = region
                        draft.update(mark)
                        save()
                    }
                )
                .overlay {
                    if pictures[key] == nil && !(isVideo && pictures.keys.contains { $0.hasPrefix(current + "@") }) {
                        ProgressView().tint(.white)
                    }
                }
                if isVideo { videoControls }
                tools
                list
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
                    Button("Send") { composing = true }
                        .disabled(draft.marks.isEmpty)
                        .accessibilityIdentifier("marks-send")
                }
            }
            .toolbarBackground(.visible, for: .navigationBar)
        }
        .preferredColorScheme(.dark)
        .task {
            if let saved = model.markDrafts[message] {
                draft = saved
                draft.blobs = items.map(\.id)
            }
            await load(current)
        }
        .onChange(of: current) { _, id in
            selected = nil
            pendingIn = nil
            Task { await load(id) }
        }
        .onDisappear {
            videos.values.forEach { $0.stop() }
        }
        .sheet(item: $noting) { target in
            NoteSheet(number: target.number, summary: target.summary, note: draft.mark(target.id)?.note ?? "") { note in
                guard var mark = draft.mark(target.id) else { return }
                mark.note = note
                draft.update(mark)
                save()
            } delete: {
                remove(target.id)
            }
            .presentationDetents([.height(300), .large])
        }
        .sheet(isPresented: $composing) {
            SendMarksSheet(draft: $draft, sending: sending, problem: problem) {
                Task { await send() }
            }
            .presentationDetents([.medium])
        }
    }

    // MARK: Parts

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
        .background(Color(white: 0.08))
    }

    private func thumb(_ item: MediaItem) -> UIImage? {
        if item.blob.isVideo { return Posters.cached(item.id) }
        return pictures[item.id]
    }

    private var videoControls: some View {
        VStack(spacing: 6) {
            Scrubber(
                duration: playback?.duration ?? 0, time: time, frames: strips[current] ?? [], markers: markers,
                pendingStart: pendingIn,
                began: { scrubbing = true },
                moved: { seconds in
                    times[current] = seconds
                    showFrame(exact: false)
                },
                ended: { seconds in
                    scrubbing = false
                    times[current] = seconds
                    showFrame(exact: true)
                },
                tapped: { marker in
                    selected = marker.id
                    times[current] = marker.start
                    showFrame(exact: true)
                    Haptics.select()
                }
            )
            .frame(height: ScrubberView.stripHeight + 22)
            HStack(spacing: 4) {
                RepeatButton(symbol: "backward.frame.fill", label: "Previous frame") { step(-1) }
                    .accessibilityIdentifier("marks-back")
                Text(MarkFormat.time(timeMs))
                    .font(.subheadline.monospacedDigit())
                    .frame(minWidth: 64)
                    .accessibilityIdentifier("marks-time")
                RepeatButton(symbol: "forward.frame.fill", label: "Next frame") { step(1) }
                    .accessibilityIdentifier("marks-forward")
                Spacer()
                Button {
                    addFrameMark()
                } label: {
                    Label("Frame", systemImage: "plus.square.on.square")
                }
                .accessibilityIdentifier("marks-frame")
                if let pendingIn {
                    Button {
                        addSegment(from: pendingIn)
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
                        pendingIn = time
                        Haptics.select()
                    } label: {
                        Label("In", systemImage: "arrow.left.to.line")
                    }
                    .accessibilityIdentifier("marks-in")
                }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .labelStyle(.titleAndIcon)
            if let id = selected, let mark = draft.mark(id), case .segment(let start, let end) = mark.time {
                HStack {
                    Text("Segment \(mark.number): \(MarkFormat.time(start))–\(MarkFormat.time(end))")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("In Here") { setSegment(id, start: timeMs, end: end) }
                    Button("Out Here") { setSegment(id, start: start, end: timeMs) }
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
            Picker("Tool", selection: $tool) {
                ForEach(MarkTool.allCases) { tool in
                    Label(tool.label, systemImage: tool.symbol).tag(tool)
                }
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("marks-tool")
            if let selected, let mark = draft.mark(selected) {
                Button {
                    noting = NoteTarget(mark: mark)
                } label: {
                    Image(systemName: "text.bubble")
                }
                .accessibilityLabel("Edit note")
                .accessibilityIdentifier("marks-note")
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

    private var list: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if draft.marks.isEmpty {
                        Text(isVideo ? "Draw on the frame, or add a frame or an In and Out segment." : "Draw a box or a highlight on the photo.")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .padding(16)
                    }
                    ForEach(draft.marks) { mark in
                        MarkRow(mark: mark, selected: mark.id == selected, media: items.count > 1 ? index(of: mark.blob) : nil)
                            .id(mark.id)
                            .contentShape(Rectangle())
                            .onTapGesture { jump(to: mark) }
                            .contextMenu {
                                Button { noting = NoteTarget(mark: mark) } label: { Label("Edit Note", systemImage: "text.bubble") }
                                Button(role: .destructive) { remove(mark.id) } label: { Label("Delete", systemImage: "trash") }
                            }
                        Divider().padding(.leading, 48)
                    }
                }
            }
            .frame(maxHeight: 190)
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
        noting = NoteTarget(mark: mark)
    }

    private func addFrameMark() {
        guard draft.marks.count < MarkDraft.maxMarks else { return problemToast("At most \(MarkDraft.maxMarks) marks.") }
        let mark = draft.add(Mark(blob: current, time: .at(timeMs)))
        selected = mark.id
        save()
        Haptics.select()
        noting = NoteTarget(mark: mark)
    }

    private func addSegment(from start: Double) {
        let (a, b) = (Int((min(start, time) * 1000).rounded()), Int((max(start, time) * 1000).rounded()))
        pendingIn = nil
        guard b > a else { return problemToast("Move to another time to end the segment.") }
        let mark = draft.add(Mark(blob: current, time: .segment(start: a, end: b)))
        selected = mark.id
        save()
        Haptics.select()
        noting = NoteTarget(mark: mark)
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
            times[mark.blob] = Double(time.frameMs) / 1000
            if mark.blob == current { showFrame(exact: true) }
        }
    }

    private func step(_ frames: Int) {
        guard let playback else { return }
        let next = min(max(0, time + Double(frames) / playback.fps), playback.duration)
        // Land on a frame's start, so frames stay apart.
        times[current] = (next * playback.fps).rounded() / playback.fps
        showFrame(exact: true)
    }

    // MARK: Pictures

    private func load(_ id: String) async {
        guard let item = items.first(where: { $0.id == id }) else { return }
        if item.blob.isVideo {
            guard let playback = videos[id] else { return }
            await playback.start(model: model, at: times[id] ?? 0)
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
        guard let playback, let asset = playback.asset else { return }
        let key = self.key
        if pictures[key] != nil, exact { return }
        let seconds = time
        frameTask?.cancel()
        frameTask = Task {
            guard let image = await Posters.frame(asset, at: seconds, maxPixels: exact ? 2048 : 640, exact: exact), !Task.isCancelled
            else { return }
            // Few frames stay in memory: the one shown and those marked.
            let keep = Set(draft.marks.compactMap { mark in mark.time.map { "\(mark.blob)@\($0.frameMs)" } })
            pictures = pictures.filter { !$0.key.contains("@") || keep.contains($0.key) || $0.key == key }
            if exact || pictures[key] == nil { pictures[key] = image }
        }
    }

    // MARK: Sending

    private func send() async {
        if let problem = draft.problem(media: items.map(\.blob)) {
            self.problem = problem
            Haptics.error()
            return
        }
        sending = true
        defer { sending = false }
        var attachments: [(attachment: OutgoingAttachment, numbers: [Int])] = []
        for picture in draft.pictures {
            guard let base = await baseImage(picture) else {
                problem = "A picture to mark couldn't be loaded. Try again."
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
        guard
            model.postMarks(
                text: draft.text, topic: draft.topic, replyTo: message, marks: draft.marks, marked: marked, pictures: attachments)
        else { return }
        model.setMarkDraft(nil, for: message)
        composing = false
        dismiss()
    }

    private func baseImage(_ picture: MarkPicture) async -> UIImage? {
        guard let blob = items.first(where: { $0.id == picture.blob })?.blob else { return nil }
        if blob.isVideo {
            guard let playback = videos[blob.id] else { return nil }
            await playback.start(model: model)
            guard let asset = playback.asset else { return nil }
            return await Posters.frame(asset, at: Double(picture.timeMs ?? 0) / 1000, maxPixels: 2048, exact: true)
        }
        if let image = pictures[blob.id] { return image }
        guard let url = await model.blobURL(blob.id) else { return nil }
        return UIImage(contentsOfFile: url.path)
    }
}

struct NoteTarget: Identifiable {
    let id: String
    let number: Int
    let summary: String

    init(mark: Mark) {
        id = mark.id
        number = mark.number
        summary = mark.summary
    }
}

/// A mark's note: what the agent should do there.
struct NoteSheet: View {
    @Environment(\.dismiss) private var dismiss
    let number: Int
    let summary: String
    @State var note: String
    var done: (String) -> Void
    var delete: () -> Void
    @FocusState private var focused: Bool

    init(number: Int, summary: String, note: String, done: @escaping (String) -> Void, delete: @escaping () -> Void) {
        self.number = number
        self.summary = summary
        _note = State(initialValue: note)
        self.done = done
        self.delete = delete
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    NumberBadge(number: number)
                    Text(summary).font(.subheadline).foregroundStyle(.secondary)
                }
                TextField("What should change here?", text: $note, axis: .vertical)
                    .lineLimit(3...8)
                    .focused($focused)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("note-field")
                HStack {
                    Text("Not drawn on the picture; the agent reads it.")
                    Spacer()
                    Text("\(note.count)/\(Mark.maxNote)").monospacedDigit()
                        .foregroundStyle(note.count > Mark.maxNote ? Color.red : .secondary)
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                Spacer()
            }
            .padding()
            .navigationTitle("Note")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Delete Mark", role: .destructive) {
                        delete()
                        dismiss()
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") {
                        done(String(note.prefix(Mark.maxNote)))
                        dismiss()
                    }
                    .accessibilityIdentifier("note-done")
                }
            }
        }
        .onAppear { focused = true }
    }
}

/// Optional words to go with the marks, then send.
struct SendMarksSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Binding var draft: MarkDraft
    var sending: Bool
    var problem: String?
    var send: () -> Void

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                let pictures = draft.pictures.count
                Text("\(draft.marks.count == 1 ? "1 mark" : "\(draft.marks.count) marks")\(pictures > 0 ? " on \(pictures == 1 ? "1 picture" : "\(pictures) pictures")" : "")")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                TextField("Add a message (optional)", text: $draft.text, axis: .vertical)
                    .lineLimit(2...6)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("marks-text")
                if let problem {
                    Label(problem, systemImage: "exclamationmark.triangle")
                        .font(.footnote)
                        .foregroundStyle(.red)
                }
                Spacer()
            }
            .padding()
            .navigationTitle("Send Marks")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if sending {
                        ProgressView()
                    } else {
                        Button("Send", action: send)
                            .bold()
                            .accessibilityIdentifier("marks-send-confirm")
                    }
                }
            }
        }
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
                Text([media.map { "Item \($0)" }, mark.summary].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Text(mark.note.isEmpty ? "No note" : mark.note)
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
    let item: MediaItem
    let image: UIImage?
    let count: Int
    let current: Bool

    var body: some View {
        Color(white: 0.15)
            .frame(width: 48, height: 48)
            .overlay {
                if let image {
                    Image(uiImage: image).resizable().scaledToFill()
                } else {
                    Image(systemName: item.blob.isVideo ? "video" : "photo").foregroundStyle(.secondary)
                }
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
            .accessibilityLabel(item.blob.isVideo ? "Video" : "Photo")
            .accessibilityIdentifier("marks-item-\(item.id)")
    }
}
