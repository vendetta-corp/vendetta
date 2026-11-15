import AVFoundation
import MuxscopeKit
import SwiftUI
import UIKit

/// The owner's marks as their reply shows them: each marked photo or frame
/// with its highlights and numbers, then the numbered notes. A tap opens the
/// media there.
struct MarkedReply: View {
    @Environment(\.staticMessages) private var staticMessages
    let message: Message
    let marks: [Mark]
    @State private var viewing: GalleryStart?

    private var plan: [MarkPicture] {
        var draft = MarkDraft(message: message.replyTo ?? "", topic: message.topic, blobs: [], numbered: marks)
        draft.audio = media.filter(\.isAudioFile).map(\.id)
        return draft.pictures
    }

    private var media: [Blob] { message.marked ?? [] }

    /// What was said for a mark, or for the reply itself (`mark` nil).
    private func spoken(_ mark: Int?) -> Spoken? { message.spoken?.first { $0.mark == mark } }

    /// A recording that plays while Muxscope keeps it, and what it said once transcribed.
    @ViewBuilder
    private func voice(_ spoken: Spoken) -> some View {
        if let blob = spoken.blob, !message.isHistory {
            AudioBubble(blob: blob, owner: true)
        }
        if let transcript = spoken.transcript, !transcript.isEmpty {
            Text(transcript).font(.subheadline)
        } else if message.delivery != .failed && message.delivery != .rejected {
            Text("Transcribing…").font(.caption).opacity(0.75)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let reply = spoken(nil) {
                voice(reply)
                    .accessibilityIdentifier("marked-spoken-reply")
            }
            ForEach(Array(plan.enumerated()), id: \.offset) { _, picture in
                if let blob = media.first(where: { $0.id == picture.blob }) {
                    MarkedPictureView(
                        blob: blob, timeMs: picture.timeMs, marks: marks.filter { picture.numbers.contains($0.number) },
                        times: plan.filter { $0.blob == blob.id }.compactMap(\.timeMs))
                        .onTapGesture { viewing = GalleryStart(id: blob.id, time: Double(picture.timeMs ?? 0) / 1000) }
                }
            }
            // Media with marks but no picture: a video's segments, or a sound, which plays here.
            ForEach(media.filter { blob in !plan.contains { $0.blob == blob.id } }) { blob in
                if blob.isAudioFile {
                    AudioFileRow(blob: blob, label: "")
                } else {
                Button {
                    viewing = GalleryStart(id: blob.id)
                } label: {
                    Label(blob.isGone ? "Video no longer kept" : "Video \(blob.fileName ?? "")", systemImage: blob.isGone ? "video.slash" : "video")
                        .font(.caption)
                }
                .buttonStyle(.plain)
                .disabled(blob.isGone)
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                ForEach(marks) { mark in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(mark.number)")
                            .font(.caption2.bold().monospacedDigit())
                            .foregroundStyle(.black)
                            .frame(width: 18, height: 18)
                            .background(Color(uiColor: MarkDrawing.ink), in: Circle())
                        VStack(alignment: .leading, spacing: 1) {
                            if let cue = mark.cue {
                                CueMarkText(mark: mark, cue: cue, video: media.first { $0.id == mark.blob })
                            } else if !mark.summary.isEmpty, mark.time != nil {
                                Text(mark.summary).font(.caption2).opacity(0.75)
                            }
                            let said = spoken(mark.number)
                            // A cue suggestion says it all; a note is extra.
                            if !mark.note.isEmpty || (said == nil && mark.cue == nil) {
                                Text(mark.note.isEmpty ? "No note" : mark.note)
                                    .font(.subheadline)
                                    .opacity(mark.note.isEmpty ? 0.7 : 1)
                            }
                            if let said { voice(said) }
                        }
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("marked-note-\(mark.number)")
                }
            }
        }
        .fullScreenCover(item: $viewing) { start in
            MediaViewer(
                items: media.filter { !$0.isGone }.map { MediaItem(blob: $0, message: "", topic: message.topic) },
                start: start.id, time: start.time, marks: marks)
        }
    }
}

/// One marked photo or video frame, with its marks drawn over it.
struct MarkedPictureView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    let timeMs: Int?
    let marks: [Mark]
    /// The message's other times on the same video, read in the same pass.
    var times: [Int] = []
    @State private var image: UIImage?
    @State private var outcome: MarkedFrames.Outcome?
    @State private var attempt = 0

    static let width: CGFloat = 240

    /// What shows until the picture does.
    enum Placeholder: Equatable {
        case loading
        /// Muxscope no longer has it: said only when it says so.
        case gone
        /// Couldn't be read this time: tap, come back, or come online to try again.
        case retry
    }

    static func placeholder(blob: Blob, outcome: MarkedFrames.Outcome?) -> Placeholder {
        if blob.isGone || outcome == .gone { return .gone }
        return outcome == .failed ? .retry : .loading
    }

    private var aspect: Double {
        let measured = image.map { $0.size.width / max($0.size.height, 1) } ?? blob.aspectRatio ?? 4 / 3
        return measured.isFinite && measured > 0.05 ? min(measured, 20) : 4 / 3
    }

    static let maxHeight: CGFloat = 300

    private var size: CGSize {
        let width = min(Self.width, Self.maxHeight * aspect)
        return CGSize(width: width, height: width / aspect)
    }

    var body: some View {
        Color.black.opacity(0.25)
            .frame(width: size.width, height: size.height)
            .overlay {
                if let image {
                    Image(uiImage: image).resizable().scaledToFit()
                } else {
                    switch Self.placeholder(blob: blob, outcome: outcome) {
                    case .gone:
                        Label("No longer available", systemImage: blob.isVideo ? "video.slash" : "photo.badge.exclamationmark")
                            .font(.caption)
                    case .retry:
                        Button {
                            attempt += 1
                        } label: {
                            Label("Couldn't load. Retry", systemImage: "arrow.clockwise")
                                .font(.caption)
                                .padding(.horizontal, 10)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("marked-retry")
                    case .loading:
                        if !staticMessages { ProgressView() }
                    }
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if let timeMs, blob.isVideo {
                    Text(MarkFormat.time(timeMs))
                        .font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(.white)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(.black.opacity(0.55), in: Capsule())
                        .padding(5)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contentShape(Rectangle())
            // Again on a tap, when the row comes back into view, and when the app comes back online.
            .task(id: "\(blob.id)@\(timeMs ?? -1) \(model.isOnline) \(attempt)") {
                guard image == nil, !blob.isGone, !staticMessages, model.canRead(blob) else { return }
                if outcome == .failed { outcome = nil }
                // The picture as sent: its marks drawn in, at the size shown.
                let marks = marks
                switch await MarkedFrames.image(blob, timeMs: timeMs, among: times, model: model) {
                case .image(let base):
                    image = MarkDrawing.render(base, marks: marks, maxPixels: 720)
                    outcome = image == nil ? .failed : nil
                case let other:
                    outcome = other
                }
            }
            .accessibilityLabel(blob.isVideo ? "Marked frame" : "Marked photo")
            .accessibilityIdentifier("marked-\(blob.id)-\(timeMs ?? 0)")
    }
}

/// Photos and video frames shown under sent marks, kept in memory. A
/// video's frames in one message come from one asset, read in one pass:
/// its kept copy once there is one, else its stream.
enum MarkedFrames {
    enum Outcome: Equatable {
        case image(UIImage)
        /// Muxscope said the copy is gone.
        case gone
        /// Not read this time; trying again may.
        case failed
    }

    @MainActor private static var cache: [String: UIImage] = [:]
    @MainActor private static var reading: [String: Task<Void, Never>] = [:]
    /// Assets opened for marked frames, by blob: tests read it.
    @MainActor private(set) static var opened: [String: Int] = [:]

    private static func key(_ blob: Blob, _ timeMs: Int?) -> String { "\(blob.id)@\(blob.isVideo ? timeMs ?? 0 : -1)" }

    @MainActor
    static func image(_ blob: Blob, timeMs: Int?, among times: [Int] = [], model: AppModel) async -> Outcome {
        let key = key(blob, timeMs)
        if let hit = cache[key] { return .image(hit) }
        if blob.isGone || gone(blob, model) { return .gone }
        if blob.isVideo {
            // A read under way for this video may bring this frame too.
            if let read = reading[blob.id] {
                await read.value
                if let hit = cache[key] { return .image(hit) }
            }
            let wanted = Set(times + [timeMs ?? 0]).filter { cache[Self.key(blob, $0)] == nil }.sorted()
            let read = Task { await readFrames(blob, at: wanted, model: model) }
            reading[blob.id] = read
            await read.value
            if reading[blob.id] == read { reading[blob.id] = nil }
            if let hit = cache[key] { return .image(hit) }
            return gone(blob, model) ? .gone : .failed
        }
        guard let url = await model.blobURL(blob.id), let image = await Thumbnails.load(url, pixels: 720), usable(image) else {
            return .failed
        }
        store([(key, image)])
        return .image(image)
    }

    @MainActor
    private static func readFrames(_ blob: Blob, at times: [Int], model: AppModel) async {
        guard !times.isEmpty, let url = await model.videoURL(blob) else { return }
        opened[blob.id, default: 0] += 1
        let frames = await Posters.exactFrames(AVURLAsset(url: url), at: times.map { Double($0) / 1000 }, maxPixels: 720)
        let read = zip(times, frames).compactMap { time, frame in frame.flatMap { usable($0.image) ? (key(blob, time), $0.image) : nil } }
        // Nothing read: the grant may be one Muxscope forgot (a restart, or
        // past its 64), or the kept copy may be bad; the next try asks anew.
        if read.isEmpty {
            if url == model.videoCache.file(blob) { model.videoCache.drop(blob.id) }
            model.dropGrant(blob.id)
        }
        store(read)
    }

    @MainActor
    private static func gone(_ blob: Blob, _ model: AppModel) -> Bool {
        if case .gone? = model.mediaGrants[blob.id] { return true }
        return false
    }

    private static func usable(_ image: UIImage) -> Bool { image.size.width >= 1 && image.size.height >= 1 }

    /// At most this many frames stay in memory.
    static let limit = 40

    /// Keeps a read's frames, making room by letting go of others, never of the frames just read.
    @MainActor
    static func store(_ frames: [(key: String, image: UIImage)]) {
        let keeping = Set(frames.map(\.key))
        let over = cache.count + frames.count - limit
        if over > 0 {
            for key in cache.keys.filter({ !keeping.contains($0) }).prefix(over) { cache[key] = nil }
        }
        for (key, image) in frames { cache[key] = image }
    }

    @MainActor
    static var cached: Int { cache.count }

    @MainActor
    static func cached(_ blob: Blob, _ timeMs: Int?) -> Bool { cache[key(blob, timeMs)] != nil }

    @MainActor
    static func clear() {
        cache = [:]
        opened = [:]
    }
}

/// A cue mark as the owner sent it: what it does, on which track and cue,
/// and the words, current → suggested.
struct CueMarkText: View {
    @Environment(AppModel.self) private var model
    let mark: Mark
    let cue: CueMark
    let video: Blob?

    private var track: Subtitle? { video?.subtitles?.first { $0.id == cue.track } }

    /// "Change narration cue 3", "New narration cue after 3, at 0:11.5", "Note on narration cue 2".
    static func heading(_ cue: CueMark, role: Subtitle.Role?, atMs: Int?) -> String {
        subtitleCueHeading(edit: cue.edit?.rawValue, cue: UInt32(max(0, cue.cue)), role: role?.rawValue, atMs: atMs.map(Int64.init))
    }

    /// The cue's words now and the suggestion: "“now” → “then”".
    static func words(_ cue: CueMark, current: String?) -> String? {
        subtitleCueWords(edit: cue.edit?.rawValue, current: current, suggest: cue.suggest)
    }

    var body: some View {
        let current = track.flatMap { model.subtitles.cues[$0.id] }?.first { $0.number == cue.cue }?.text
        VStack(alignment: .leading, spacing: 1) {
            Text(Self.heading(cue, role: track?.role, atMs: cue.edit == .add ? mark.time?.frameMs : nil) + (track.map { " · \($0.title)" } ?? ""))
                .font(.caption2).opacity(0.75)
            if let words = Self.words(cue, current: cue.edit == .add ? nil : current) {
                Text(words).font(.subheadline).strikethrough(cue.edit == .remove)
            }
        }
        .task(id: track?.id) {
            if let track, cue.edit != .add { _ = await model.subtitles.load(track, model: model) }
        }
        .accessibilityIdentifier("cue-mark-\(mark.number)")
    }
}

/// The owner's marks on plugin pages, as their message shows them: each
/// numbered, with what it is on and its note, and a link to each page.
struct PageMarksReply: View {
    @Environment(\.openPluginPage) private var openPage
    let marks: [WirePageMarkShown]

    var body: some View {
        let pages = marks.reduce(into: [(plugin: String, page: String)]()) { list, mark in
            if !list.contains(where: { $0.plugin == mark.plugin && $0.page == mark.page }) { list.append((mark.plugin, mark.page)) }
        }
        VStack(alignment: .leading, spacing: 8) {
            ForEach(marks, id: \.number) { mark in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text("\(mark.number)")
                        .font(.caption2.bold().monospacedDigit())
                        .foregroundStyle(.black)
                        .frame(width: 18, height: 18)
                        .background(Color(uiColor: MarkDrawing.ink), in: Circle())
                    VStack(alignment: .leading, spacing: 1) {
                        Text([mark.item, mark.where].compactMap { $0 }.joined(separator: " · "))
                            .font(.caption2).opacity(0.75)
                        Text(mark.note).font(.subheadline)
                    }
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("page-mark-note-\(mark.number)")
            }
            ForEach(pages, id: \.page) { page in
                Button {
                    openPage?(page.plugin, page.page)
                } label: {
                    Label("Open the page", systemImage: "doc.text.magnifyingglass").font(.caption.weight(.semibold))
                }
                .buttonStyle(.plain)
                .disabled(openPage == nil)
                .accessibilityIdentifier("page-marks-open-\(page.page)")
            }
        }
    }
}
