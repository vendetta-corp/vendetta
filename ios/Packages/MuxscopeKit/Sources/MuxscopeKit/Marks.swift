import Foundation

/// A point on a picture, normalized 0 to 1 from its top left.
public struct MarkPoint: Equatable, Sendable, Codable {
    public var x: Double
    public var y: Double

    public init(_ x: Double, _ y: Double) {
        self.x = x
        self.y = y
    }

    public init(from decoder: Decoder) throws {
        var container = try decoder.unkeyedContainer()
        x = try container.decode(Double.self)
        y = try container.decode(Double.self)
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.unkeyedContainer()
        try container.encode(x)
        try container.encode(y)
    }

    var kit: KitPoint { KitPoint(x: x, y: y) }
}

/// A rectangle on a picture, normalized 0 to 1 from its top left.
public struct MarkRect: Equatable, Sendable, Codable {
    public var x: Double
    public var y: Double
    public var w: Double
    public var h: Double

    public init(x: Double, y: Double, w: Double, h: Double) {
        self.x = x
        self.y = y
        self.w = w
        self.h = h
    }

    /// Kept inside the picture and at least `minimum` a side.
    public func clamped(minimum: Double = 0.01) -> MarkRect {
        let rect = markRectClamped(rect: kit, minimum: minimum)
        return MarkRect(x: rect.x, y: rect.y, w: rect.w, h: rect.h)
    }

    public var isValid: Bool { markRectValid(rect: kit) }

    var kit: KitRect { KitRect(x: x, y: y, w: w, h: h) }
}

/// A highlighter stroke: `width` is a fraction of the picture's width.
public struct MarkStroke: Equatable, Sendable, Codable {
    public var width: Double
    public var points: [MarkPoint]

    public static let maxPoints = 64
    public static let maxWidth = 0.25

    public init(width: Double, points: [MarkPoint]) {
        self.width = width
        self.points = points
    }

    /// As sent: points inside the picture, at most `maxPoints`, width within bounds.
    public func simplified(aspect: Double = 1) -> MarkStroke {
        MarkStroke(
            width: markStrokeWidth(width: width),
            points: markStrokePoints(points: points.map(\.kit), aspect: aspect).map { MarkPoint($0.x, $0.y) })
    }

    /// Its points' bounds, widened by half its width (in the picture's
    /// height units through `aspect`, width over height), clamped to the picture.
    public func bounds(aspect: Double = 1) -> MarkRect {
        let rect = markStrokeBounds(width: width, points: points.map(\.kit), aspect: aspect)
        return MarkRect(x: rect.x, y: rect.y, w: rect.w, h: rect.h)
    }

    public var isValid: Bool { markStrokeValid(width: width, points: points.map(\.kit)) }
}

/// Where on a picture a mark is.
public enum MarkRegion: Equatable, Sendable, Codable {
    case rect(MarkRect)
    case stroke(MarkStroke)

    public func bounds(aspect: Double = 1) -> MarkRect {
        switch self {
        case .rect(let rect): rect
        case .stroke(let stroke): stroke.bounds(aspect: aspect)
        }
    }

    public var isValid: Bool {
        switch self {
        case .rect(let rect): rect.isValid
        case .stroke(let stroke): stroke.isValid
        }
    }
}

/// When in a video a mark is: one frame, or a segment.
public enum MarkTime: Equatable, Sendable, Codable {
    case at(Int)
    case segment(start: Int, end: Int)

    /// The frame a region on it is drawn on.
    public var frameMs: Int {
        switch self {
        case .at(let ms): ms
        case .segment(let start, _): start
        }
    }
}

/// The owner's note on a place in a photo or video.
public struct Mark: Equatable, Sendable, Codable, Identifiable {
    /// The app's own handle while editing; never sent.
    public var id: String
    public var number: Int
    public var blob: String
    public var note: String
    public var time: MarkTime?
    public var region: MarkRegion?
    /// Order of creation, which breaks ties in numbering.
    public var seq: Int
    /// The note spoken, as recorded on this device until sent; never in `json`.
    public var voice: Blob?
    /// On a subtitle cue: which, and what the owner suggests.
    public var cue: CueMark?

    public static let maxNote = 1_000

    /// A note's length as Muxscope counts it: Unicode scalars, not characters.
    public static func noteLength(_ note: String) -> Int { Int(markNoteLength(note: note)) }

    /// A note cut to what Muxscope takes, by scalars.
    public static func fitted(_ note: String) -> String {
        markFitted(note: note)
    }

    /// As Muxscope refuses them: control characters (category Cc) but newline.
    /// Joiners and other format characters, as in joined emoji, are fine.
    public static func hasControl(_ note: String) -> Bool {
        markHasControl(note: note)
    }

    public init(
        id: String = UUID().uuidString, number: Int = 0, blob: String, note: String = "", time: MarkTime? = nil,
        region: MarkRegion? = nil, seq: Int = 0, voice: Blob? = nil, cue: CueMark? = nil
    ) {
        self.voice = voice
        self.cue = cue
        self.id = id
        self.number = number
        self.blob = blob
        self.note = note
        self.time = time
        self.region = region
        self.seq = seq
    }

    init(wire: WireMark) {
        let time: MarkTime? =
            if let at = wire.at_ms { .at(Int(at)) }
            else if let start = wire.start_ms, let end = wire.end_ms { .segment(start: Int(start), end: Int(end)) }
            else { nil }
        let region: MarkRegion? =
            if let rect = wire.rect { .rect(MarkRect(x: rect.x, y: rect.y, w: rect.w, h: rect.h)) }
            else if let stroke = wire.stroke {
                .stroke(MarkStroke(width: stroke.width, points: stroke.points.compactMap { $0.count == 2 ? MarkPoint($0[0], $0[1]) : nil }))
            } else { nil }
        let cue: CueMark? =
            if let track = wire.track, let number = wire.cue {
                CueMark(track: track, cue: Int(number), edit: wire.cue_edit.flatMap { CueEdit(rawValue: $0.rawValue) }, suggest: wire.suggest)
            } else { nil }
        self.init(
            id: "mark-\(wire.number)", number: Int(wire.number), blob: wire.blob, note: wire.note ?? "", time: time,
            region: region, seq: Int(wire.number), cue: cue)
    }

    /// As `send` takes it.
    public var json: JSON {
        var object: [String: JSON] = ["number": .number(Double(number)), "blob": .string(blob), "note": .string(note)]
        switch time {
        case .at(let ms): object["at_ms"] = .number(Double(ms))
        case .segment(let start, let end):
            object["start_ms"] = .number(Double(start))
            object["end_ms"] = .number(Double(end))
        case nil: break
        }
        switch region {
        case .rect(let rect):
            object["rect"] = ["x": .number(rect.x), "y": .number(rect.y), "w": .number(rect.w), "h": .number(rect.h)]
        case .stroke(let stroke):
            object["stroke"] = [
                "width": .number(stroke.width),
                "points": .array(stroke.points.map { [.number($0.x), .number($0.y)] }),
            ]
        case nil: break
        }
        if let cue {
            object["track"] = .string(cue.track)
            object["cue"] = .number(Double(cue.cue))
            if let edit = cue.edit { object["cue_edit"] = .string(edit.rawValue) }
            if let suggest = cue.suggest { object["suggest"] = .string(suggest) }
        }
        return .object(object)
    }

    /// How the mark reads in a list: its time, if any, and kind.
    public var summary: String {
        let region: String? =
            switch region {
            case .rect: "rect"
            case .stroke: "stroke"
            case nil: nil
            }
        return switch time {
        case .at(let ms): markSummary(at: Int64(ms), start: nil, end: nil, region: region)
        case .segment(let start, let end): markSummary(at: nil, start: Int64(start), end: Int64(end), region: region)
        case nil: markSummary(at: nil, start: nil, end: nil, region: region)
        }
    }
}

/// A spoken note on a mark, or the spoken reply (`mark` nil): its recording
/// while Muxscope keeps it, and its transcript once sent.
public struct Spoken: Equatable, Sendable, Codable {
    public var mark: Int?
    public var blob: Blob?
    public var transcript: String?

    public init(mark: Int?, blob: Blob?, transcript: String?) {
        self.mark = mark
        self.blob = blob
        self.transcript = transcript
    }

    init(wire: WireSpoken) {
        self.init(mark: wire.mark.map(Int.init), blob: wire.blob.map(Blob.init(wire:)), transcript: wire.transcript)
    }
}

/// One picture sent with marks: a photo, or one video frame, and the numbers it shows.
public struct MarkPicture: Equatable, Sendable {
    public var blob: String
    /// The frame, for a video.
    public var timeMs: Int?
    public var numbers: [Int]
}

/// The owner's unsent marks on one message's media, kept when the editor closes.
public struct MarkDraft: Equatable, Sendable, Codable {
    public var message: String
    public var topic: String?
    /// The message's photos and videos, in the order they are shown.
    public var blobs: [String]
    /// The audio files among `blobs`: their marks are times, never on a picture.
    public var audio: [String]?
    public private(set) var marks: [Mark] = []
    public var text: String = ""
    /// The reply spoken instead of written, as recorded on this device.
    public var replyVoice: Blob?
    private var nextSeq = 1

    /// Voice a send may carry, all clips together. One place, until Muxscope says its own.
    public static let maxVoiceSeconds = 15 * 60
    public static let maxVoiceBytes = 16 * 1024 * 1024
    public static let maxClips = 21

    /// Every recording the draft holds: the marks' notes, then the reply.
    public var clips: [Blob] { marks.compactMap(\.voice) + (replyVoice.map { [$0] } ?? []) }

    /// The seconds a new recording may take, all of the send's clips sharing
    /// `maxSeconds`; `replacing` is the clip it takes the place of, whose time
    /// is free again.
    public func voiceSecondsLeft(maxSeconds: Int, replacing: Blob? = nil) -> Int {
        let used = clips.filter { $0.id != replacing?.id }.reduce(0) { $0 + ($1.duration ?? 0) }
        return max(0, maxSeconds - used)
    }

    /// Why its recordings can't go together, else nil.
    public func voiceProblem(maxSeconds: Int = MarkDraft.maxVoiceSeconds) -> String? {
        let clips = clips
        return markVoiceProblem(
            seconds: clips.map { Int64($0.duration ?? 0) }, bytes: clips.map { Int64($0.size) }, maxSeconds: Int64(maxSeconds))
    }

    public static let maxMarks = 20
    public static let maxPictures = 10

    public init(message: String, topic: String?, blobs: [String]) {
        self.message = message
        self.topic = topic
        self.blobs = blobs
    }

    /// Marks already numbered, as a sent message carries them.
    public init(message: String, topic: String?, blobs: [String], numbered: [Mark]) {
        self.init(message: message, topic: topic, blobs: blobs)
        marks = numbered.sorted { $0.number < $1.number }
        nextSeq = (marks.map(\.seq).max() ?? 0) + 1
    }

    public var isEmpty: Bool { marks.isEmpty && text.isEmpty && replyVoice == nil }

    /// Adds a mark and returns it, numbered.
    @discardableResult
    public mutating func add(_ mark: Mark) -> Mark {
        var mark = mark
        mark.seq = nextSeq
        nextSeq += 1
        marks.append(mark)
        renumber()
        return marks.first { $0.id == mark.id } ?? mark
    }

    public mutating func update(_ mark: Mark) {
        guard let index = marks.firstIndex(where: { $0.id == mark.id }) else { return }
        var mark = mark
        mark.seq = marks[index].seq
        marks[index] = mark
        renumber()
    }

    public mutating func remove(_ id: String) {
        marks.removeAll { $0.id == id }
        renumber()
    }

    public func mark(_ id: String) -> Mark? { marks.first { $0.id == id } }

    /// The change, remove, or note mark on one cue, if any.
    public func cueMark(video: String, track: String, cue: Int) -> Mark? {
        marks.first { $0.blob == video && $0.cue?.track == track && $0.cue?.cue == cue && $0.cue?.edit != .add }
    }

    /// Sets what the owner did to a cue. Editing a mark (`editing`) replaces
    /// it, keeping its spoken note; nil clears it. A change, remove, or note
    /// replaces the cue's own mark, one per cue; an add is a mark of its own.
    @discardableResult
    public mutating func setCue(_ mark: Mark?, editing: String? = nil) -> Mark? {
        let existing = editing.flatMap(self.mark)
            ?? mark.flatMap { mark in
                mark.cue?.edit == .add ? nil : mark.cue.flatMap { cueMark(video: mark.blob, track: $0.track, cue: $0.cue) }
            }
        guard var mark else {
            if let existing { remove(existing.id) }
            return nil
        }
        guard let existing else { return add(mark) }
        mark.id = existing.id
        if mark.voice == nil { mark.voice = existing.voice }
        update(mark)
        return self.mark(mark.id)
    }

    public func marks(on blob: String) -> [Mark] { marks.filter { $0.blob == blob } }

    /// Numbered across the message: by media in the order shown, then time,
    /// then creation; a video's cue marks after its other marks, as made.
    mutating func renumber() {
        let order = Dictionary(blobs.enumerated().map { ($1, $0) }, uniquingKeysWith: { first, _ in first })
        marks.sort { a, b in
            let (ia, ib) = (order[a.blob] ?? .max, order[b.blob] ?? .max)
            if ia != ib { return ia < ib }
            // A video's cue suggestions follow its frame marks, in the order made.
            if (a.cue == nil) != (b.cue == nil) { return a.cue == nil }
            if a.cue != nil { return a.seq < b.seq }
            let (ta, tb) = (a.time?.frameMs ?? 0, b.time?.frameMs ?? 0)
            if ta != tb { return ta < tb }
            return a.seq < b.seq
        }
        for index in marks.indices { marks[index].number = index + 1 }
    }

    /// The pictures to send: one per photo with marks, and one per video
    /// frame with a region or a frame mark. A segment without a region joins
    /// its first frame's picture when there is one.
    public var pictures: [MarkPicture] {
        var pictures: [MarkPicture] = []
        func key(_ mark: Mark) -> Int? { mark.time?.frameMs }
        // Cue marks go as words and audio marks as times, never on a picture.
        let audio = Set(audio ?? [])
        let marks = marks.filter { $0.cue == nil && !audio.contains($0.blob) }
        for mark in marks {
            let wantsOwn: Bool
            switch (mark.time, mark.region) {
            case (_, .some): wantsOwn = true
            case (.at, nil): wantsOwn = true
            default: wantsOwn = false
            }
            if let index = pictures.firstIndex(where: { $0.blob == mark.blob && $0.timeMs == key(mark) }) {
                pictures[index].numbers.append(mark.number)
            } else if wantsOwn {
                pictures.append(MarkPicture(blob: mark.blob, timeMs: key(mark), numbers: [mark.number]))
            }
        }
        // A segment counted before its frame's picture appeared.
        for mark in marks where mark.region == nil {
            if case .segment = mark.time,
                let index = pictures.firstIndex(where: { $0.blob == mark.blob && $0.timeMs == key(mark) }),
                !pictures[index].numbers.contains(mark.number)
            {
                pictures[index].numbers.append(mark.number)
                pictures[index].numbers.sort()
            }
        }
        // Over the bound, frame marks without a region go without a picture first.
        while pictures.count > Self.maxPictures,
            let index = pictures.lastIndex(where: { picture in
                marks.filter { picture.numbers.contains($0.number) }.allSatisfy { $0.region == nil }
            })
        {
            pictures.remove(at: index)
        }
        return pictures
    }

    /// Why the marks can't be sent as they are, else nil. `media` are the
    /// message's blobs.
    public func problem(media: [Blob], cues: [String: [Cue]] = [:]) -> String? {
        if marks.isEmpty { return "Add a mark first." }
        if marks.count > Self.maxMarks { return "At most \(Self.maxMarks) marks." }
        for mark in marks {
            guard let blob = media.first(where: { $0.id == mark.blob }) else { return "Mark \(mark.number) is on media that is gone." }
            if Mark.noteLength(mark.note) > Mark.maxNote { return "Mark \(mark.number)'s note is longer than \(Mark.maxNote) characters." }
            if Mark.hasControl(mark.note) { return "Mark \(mark.number)'s note has a control character." }
            if let region = mark.region, !region.isValid { return "Mark \(mark.number) is outside the picture." }
            if let cue = mark.cue {
                if let problem = CueMarks.problem(mark, cue, on: blob, cues: cues[cue.track]) { return problem }
                continue
            }
            if blob.isVideo || blob.isAudioFile {
                if blob.isAudioFile, mark.region != nil { return "Mark \(mark.number): an audio mark is a time or a segment." }
                guard let time = mark.time else { return "Mark \(mark.number) needs a time." }
                let duration = blob.durationMs ?? .max
                switch time {
                case .at(let ms) where ms < 0 || ms > duration: return "Mark \(mark.number) is past the video's end."
                case .segment(let start, let end) where start < 0 || end > duration || start >= end:
                    return "Mark \(mark.number)'s segment must end after it starts."
                default: break
                }
            } else {
                if mark.time != nil { return "Mark \(mark.number) can't have a time on a photo." }
                if mark.region == nil { return "Mark \(mark.number) needs a place on the photo." }
            }
        }
        if pictures.count > Self.maxPictures {
            return "At most \(Self.maxPictures) marked pictures: mark fewer frames."
        }
        if let problem = CueMarks.problem(marks, media: media, cues: cues) { return problem }
        return nil
    }
}

public enum MarkFormat {
    /// `0:03.2`, `1:02:03.5`: tenths are enough to read.
    public static func time(_ ms: Int) -> String {
        markFormatTime(ms: Int64(ms))
    }

    /// `0:42`: a video's length on its tile.
    public static func duration(_ ms: Int) -> String {
        markFormatDuration(ms: Int64(ms))
    }
}

public enum StrokeSimplifier {
    /// Ramer–Douglas–Peucker with a growing tolerance until at most `max`
    /// points remain, then even sampling. `aspect` (width over height) makes
    /// distances square on the picture.
    public static func simplify(_ points: [MarkPoint], max: Int, aspect: Double = 1) -> [MarkPoint] {
        markSimplify(points: points.map(\.kit), max: UInt32(Swift.max(2, max)), aspect: aspect).map { MarkPoint($0.x, $0.y) }
    }
}

/// A marked send as it went, kept on this device with its pictures and
/// recordings until Muxscope reports the agent accepted it, so a rejected or
/// failed one can be sent again whole.
public struct MarkSend: Codable, Equatable, Sendable {
    /// The draft it came from, dropped once accepted.
    public var draft: String?
    public var topic: String?
    public var replyTo: String
    public var text: String
    /// As sent, each with its recording, if spoken.
    public var marks: [Mark]
    public var marked: [Blob]
    public var replyVoice: Blob?

    public init(draft: String?, topic: String?, replyTo: String, text: String, marks: [Mark], marked: [Blob], replyVoice: Blob?) {
        self.draft = draft
        self.topic = topic
        self.replyTo = replyTo
        self.text = text
        self.marks = marks
        self.marked = marked
        self.replyVoice = replyVoice
    }

    /// The recordings, each with the mark it speaks for, the reply's last.
    public var voices: [(clip: Blob, mark: Int?)] {
        marks.compactMap { mark in mark.voice.map { (clip: $0, mark: Optional(mark.number)) } }
            + (replyVoice.map { [(clip: $0, mark: Int?.none)] } ?? [])
    }

    public var clips: [Blob] { voices.map(\.clip) }

    /// The words sent: none when the reply is spoken.
    public var sentText: String { replyVoice == nil ? text.trimmingCharacters(in: .whitespacesAndNewlines) : "" }

    /// The marks as the message shows them: recordings live in `spoken`.
    public var shownMarks: [Mark] { marks.map { var mark = $0; mark.voice = nil; return mark } }

    /// The sends among `sends` whose message the agent accepted.
    public static func accepted(_ sends: [String: MarkSend], in state: ChatState) -> [String] {
        sends.compactMap { client, send in
            state.sent(clientId: client, in: send.topic)?.delivery == .accepted ? client : nil
        }
        .sorted()
    }
}

/// Where frames can be marked: an exact frame at the very end usually can't
/// be read, so times stop one frame before it, within the length Muxscope gives.
public enum VideoFrames {
    public static func last(duration: Double, durationMs: Int?, fps: Double) -> Double {
        videoFrameLast(duration: duration, durationMs: durationMs.map(Int64.init), fps: fps)
    }

    /// Where frame `index` is read: halfway through it, clear of rounding at
    /// its edges, so a decoder reads that frame and no neighbour; at 29.97 fps
    /// frame starts aren't on round times.
    public static func middle(of index: Int, fps: Double) -> Double { videoFrameMiddle(index: Int64(index), fps: fps) }

    /// The frame showing at `seconds`.
    public static func index(at seconds: Double, fps: Double) -> Int { Int(videoFrameIndex(seconds: seconds, fps: fps)) }

    public static func clamp(_ time: Double, duration: Double, durationMs: Int?, fps: Double) -> Double {
        videoFrameClamp(time: time, duration: duration, durationMs: durationMs.map(Int64.init), fps: fps)
    }

    /// Where a video paused while playing stands: the start of the frame
    /// showing at `seconds`, the latest one starting at or before it, within
    /// the frames that can be marked.
    public static func paused(at seconds: Double, duration: Double, durationMs: Int?, fps: Double) -> Double {
        videoFramePaused(seconds: seconds, duration: duration, durationMs: durationMs.map(Int64.init), fps: fps)
    }

    /// Where Play starts: where the owner stands, or from the start once on the last frame.
    public static func playStart(_ time: Double, duration: Double, durationMs: Int?, fps: Double) -> Double {
        videoFramePlayStart(time: time, duration: duration, durationMs: durationMs.map(Int64.init), fps: fps)
    }

    /// Times to read an exact frame at: the one asked, then up to `tries` frames before it.
    public static func attempts(_ time: Double, fps: Double, tries: Int = 3) -> [Double] {
        videoFrameAttempts(time: time, fps: fps, tries: UInt32(max(0, tries)))
    }
}

/// What one marks session holds: the media of the one reply it opened on.
public enum MarkGroups {
    /// Each message's group, by message id. A live reply comes as its text
    /// message, then its photos, videos, and audio files as messages of their
    /// own: those, media alone from the same sender right after it, join it
    /// (an audio message's text is its link's label). Anything
    /// else starts the next group: a message with text (progress, another
    /// reply), another sender, or a history copy, which holds its own media.
    public static func groups(_ messages: [Message]) -> [String: String] {
        var groups: [String: String] = [:]
        var group: String?
        var sender: Sender?
        var open = false
        for message in messages {
            // A media message: its text, if any, is only a link's label (an audio file's).
            let mediaAlone = !message.isHistory && message.blobs.contains(where: \.isMarkable)
                && (message.kind == .audio || [.image, .video, .album].contains(message.kind)
                    && message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            if group == nil || !open || !mediaAlone || message.from != sender {
                group = message.id
                sender = message.from
            }
            groups[message.id] = group
            // A history copy holds its reply whole: nothing after joins it.
            open = !message.isHistory
        }
        return groups
    }
}
