import Foundation

/// A video's timed text track, as its message lists it.
public struct Subtitle: Codable, Equatable, Sendable, Identifiable {
    public enum Role: String, Codable, Sendable {
        /// The voice-over's words: a changed line is voiced again.
        case narration
        /// Text drawn on the frames.
        case onscreen
        /// Captions.
        case subtitles

        /// As the agent's prompt words it.
        public var words: String { subtitleRoleWords(role: rawValue) }
    }

    public var id: String
    public var fileName: String
    public var role: Role
    public var label: String
    public var language: String?
    /// Its cues; 0 once the copy is gone.
    public var cues: Int

    public init(id: String, fileName: String, role: Role, label: String, language: String? = nil, cues: Int) {
        self.id = id
        self.fileName = fileName
        self.role = role
        self.label = label
        self.language = language
        self.cues = cues
    }

    init(wire: WireSubtitle) {
        self.init(
            id: wire.id, fileName: wire.file_name, role: Role(rawValue: wire.role.rawValue) ?? .subtitles, label: wire.label,
            language: wire.language, cues: Int(wire.cues))
    }

    /// Its name in a switch: the label, with the language when there is one ("Narration · BG").
    public var title: String { subtitleTrackTitle(label: label, language: language) }
}

/// One timed line of a track, numbered by its place in the file from 1.
public struct Cue: Equatable, Sendable, Codable {
    public var number: Int
    public var startMs: Int
    public var endMs: Int
    public var text: String

    public init(number: Int, startMs: Int, endMs: Int, text: String) {
        self.number = number
        self.startMs = startMs
        self.endMs = endMs
        self.text = text
    }

    public var durationMs: Int { endMs - startMs }

    /// As the kit reads it in JSON.
    var json: JSON { ["number": .number(Double(number)), "startMs": .number(Double(startMs)), "endMs": .number(Double(endMs)), "text": .string(text)] }

    var kit: KitCue { KitCue(number: UInt32(number), startMs: Int64(startMs), endMs: Int64(endMs), text: text) }
}

/// The normalized WebVTT Muxscope serves a track as: `WEBVTT`, a blank line,
/// then per cue its number, `hh:mm:ss.mmm --> hh:mm:ss.mmm`, and its text
/// with `&`, `<`, `>` escaped. Read leniently: ids, settings and other
/// blocks are skipped, and cues are numbered by their place.
public enum WebVTT {
    public static func parse(_ text: String) -> [Cue]? {
        subtitleParse(text: text)?.map { Cue(number: Int($0.number), startMs: Int($0.startMs), endMs: Int($0.endMs), text: $0.text) }
    }

    /// The cues showing at `ms`, in order.
    public static func showing(_ cues: [Cue], at ms: Int) -> [Cue] { cues.filter { $0.startMs <= ms && ms < $0.endMs } }

    /// The last cue starting at or before `ms`: what an added cue at the play head follows (0 for none).
    public static func before(_ cues: [Cue], at ms: Int) -> Int { cues.last { $0.startMs <= ms }?.number ?? 0 }
}

/// A rough length for new wording, from how fast the cue was read. Client
/// only: nothing of it goes on the wire or into the prompt.
public enum CueLength {
    public struct Hint: Equatable, Sendable {
        /// Seconds the new text would take.
        public var estimate: Double
        /// The cue's own seconds; nil for an added cue.
        public var own: Double?
        /// Longer than the cue has room for: past its length × 1.2 + 0.3 s.
        public var long: Bool
        /// "≈ 3.4 s / 2.7 s", or "≈ 1.2 s" for an added cue.
        public var text: String

        init(_ hint: KitHint) {
            (estimate, own, long, text) = (hint.estimate, hint.own, hint.long, hint.text)
        }
    }

    /// For a changed cue: its rate applied to the new text.
    public static func hint(_ cue: Cue, text: String) -> Hint? {
        subtitleHint(cue: cue.kit, text: text).map(Hint.init)
    }

    /// For an added cue: the track's median rate; never long.
    public static func hint(added text: String, track cues: [Cue]) -> Hint? {
        subtitleAddedHint(text: text, cues: cues.map(\.kit)).map(Hint.init)
    }

    /// "≈ 3.4 s / 2.7 s", or "≈ 1.2 s" for an added cue.
    public static func text(_ hint: Hint) -> String { hint.text }
}

public enum CueEdit: String, Codable, Sendable {
    case change, remove, add
}

/// Which cue a mark is on, and what the owner suggests. A note alone has no `edit`.
public struct CueMark: Equatable, Sendable, Codable {
    public var track: String
    /// The cue; for an add, the cue it follows (0 before the first).
    public var cue: Int
    public var edit: CueEdit?
    public var suggest: String?

    public init(track: String, cue: Int, edit: CueEdit?, suggest: String? = nil) {
        self.track = track
        self.cue = cue
        self.edit = edit
        self.suggest = suggest
    }
}

/// Cue edits as marks, and the checks Muxscope makes before it takes them.
public enum CueMarks {
    /// Wording as Muxscope compares it: each line trimmed, outer blank lines gone.
    public static func normalized(_ text: String) -> String { subtitleNormalized(text: text) }

    /// The mark for what the owner did to a cue, or nil when it changes
    /// nothing: text edited back to what it was, with no note, is no mark;
    /// with a note it is a note alone.
    public static func mark(
        video: String, track: String, cue: Cue, edit: CueEdit?, text: String? = nil, note: String = "", spoken: Bool = false
    ) -> Mark? {
        precondition(edit != .add, "an added cue is made with `added`")
        guard let change = subtitleCueChange(edit: edit?.rawValue, cueText: cue.text, text: text ?? "", note: note, spoken: spoken)
        else { return nil }
        return Mark(
            blob: video, note: note, time: MarkTime.segment(start: cue.startMs, end: cue.endMs),
            cue: CueMark(track: track, cue: cue.number, edit: change.edit.flatMap(CueEdit.init(rawValue:)), suggest: change.suggest))
    }

    /// An added cue at `atMs`, after cue `after`, else the last cue starting
    /// at or before it. It starts within the video (`durationMs`): a track's
    /// cues may run a little past the end, but a new cue can't.
    public static func added(
        video: String, track: String, cues: [Cue], atMs: Int, text: String, note: String = "", after: Int? = nil, durationMs: Int? = nil
    ) -> Mark? {
        let suggested = normalized(text)
        guard !suggested.isEmpty else { return nil }
        let atMs = durationMs.map { min(atMs, $0) } ?? atMs
        return Mark(
            blob: video, note: note, time: .at(atMs),
            cue: CueMark(track: track, cue: after ?? WebVTT.before(cues, at: atMs), edit: .add, suggest: suggested))
    }

    /// The loaded cues of every track `media` lists, by track: two videos may
    /// share a track, which is one entry.
    public static func table(_ media: [Blob], loaded: [String: [Cue]]) -> [String: [Cue]] {
        var table: [String: [Cue]] = [:]
        for track in media.flatMap(\.tracks) where table[track.id] == nil {
            if let cues = loaded[track.id] { table[track.id] = cues }
        }
        return table
    }

    /// One cue mark against its video's track and cues.
    static func problem(_ mark: Mark, _ cueMark: CueMark, on blob: Blob, cues: [Cue]?) -> String? {
        subtitleCueProblem(mark: mark.json.serialized(), blob: blob.wire.serialized(), cues: cues?.map(\.kit), spoken: mark.voice != nil)
    }

    /// Across the send: one change, remove, or note per track and cue, and the size Muxscope takes.
    static func problem(_ marks: [Mark], media: [Blob], cues: [String: [Cue]]) -> String? {
        let (marks, media, cues) = send(marks, media: media, cues: cues)
        return subtitleSendProblem(marks: marks, media: media, cues: cues)
    }

    static func send(_ marks: [Mark], media: [Blob], cues: [String: [Cue]]) -> (String, String, String) {
        let table = JSON.object(cues.mapValues { .array($0.map(\.json)) })
        return (JSON.array(marks.map(\.json)).serialized(), JSON.array(media.map(\.wire)).serialized(), table.serialized())
    }

    /// What Muxscope takes of the marks' typed parts: 48 KiB.
    public static let maxBytes = 48 * 1024

    /// A generous estimate of the marks block Muxscope renders from the typed
    /// parts: each mark's line and notes, a cue's current and suggested text
    /// as JSON strings, and each item's and track's header.
    public static func renderedBytes(_ marks: [Mark], media: [Blob], cues: [String: [Cue]]) -> Int {
        let (marks, media, cues) = send(marks, media: media, cues: cues)
        return Int(subtitleRenderedBytes(marks: marks, media: media, cues: cues))
    }
}

extension Blob {
    /// As the wire has it, for the kit's checks.
    var wire: JSON {
        var object: [String: JSON] = ["id": .string(id), "mime": .string(mime), "size": .number(Double(size))]
        if let width { object["width"] = .number(Double(width)) }
        if let height { object["height"] = .number(Double(height)) }
        if let fileName { object["file_name"] = .string(fileName) }
        if let duration { object["duration"] = .number(Double(duration)) }
        if let durationMs { object["duration_ms"] = .number(Double(durationMs)) }
        if let subtitles {
            object["subtitles"] = .array(subtitles.map { track in
                var fields: [String: JSON] = [
                    "id": .string(track.id), "file_name": .string(track.fileName), "role": .string(track.role.rawValue),
                    "label": .string(track.label), "cues": .number(Double(track.cues)),
                ]
                if let language = track.language { fields["language"] = .string(language) }
                return .object(fields)
            })
        }
        return .object(object)
    }
}
