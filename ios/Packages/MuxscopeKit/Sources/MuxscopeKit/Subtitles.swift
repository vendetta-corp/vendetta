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
        public var words: String {
            switch self {
            case .narration: "narration"
            case .onscreen: "on-screen text"
            case .subtitles: "subtitle"
            }
        }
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
    public var title: String { language.map { "\(label) · \($0.uppercased())" } ?? label }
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
}

/// The normalized WebVTT Muxscope serves a track as: `WEBVTT`, a blank line,
/// then per cue its number, `hh:mm:ss.mmm --> hh:mm:ss.mmm`, and its text
/// with `&`, `<`, `>` escaped. Read leniently: ids, settings and other
/// blocks are skipped, and cues are numbered by their place.
public enum WebVTT {
    public static func parse(_ text: String) -> [Cue]? {
        var body = text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        if body.hasPrefix("\u{FEFF}") { body.removeFirst() }
        guard body.hasPrefix("WEBVTT") else { return nil }
        var cues: [Cue] = []
        for block in body.components(separatedBy: "\n\n").dropFirst() {
            var lines = block.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
            while lines.first?.isEmpty == true { lines.removeFirst() }
            guard let timing = lines.firstIndex(where: { $0.contains("-->") }) else { continue }
            let head = lines[0].trimmingCharacters(in: .whitespaces)
            if head.hasPrefix("NOTE") || head.hasPrefix("STYLE") || head.hasPrefix("REGION") { continue }
            let parts = lines[timing].components(separatedBy: "-->")
            guard parts.count == 2, let start = time(parts[0]),
                let end = time(parts[1].trimmingCharacters(in: .whitespaces).components(separatedBy: " ").first ?? "")
            else { continue }
            let text = lines[(timing + 1)...].map { unescape(untagged($0).trimmingCharacters(in: .whitespaces)) }
                .joined(separator: "\n").trimmingCharacters(in: .newlines)
            cues.append(Cue(number: cues.count + 1, startMs: start, endMs: end, text: text))
        }
        return cues
    }

    /// `[hh:]mm:ss.mmm` in milliseconds.
    static func time(_ text: String) -> Int? {
        let pieces = text.trimmingCharacters(in: .whitespaces).split(separator: ":")
        guard (2...3).contains(pieces.count) else { return nil }
        let seconds = pieces.last!.split(separator: ".")
        guard seconds.count == 2, let s = Int(seconds[0]), let ms = Int(seconds[1]), seconds[1].count == 3 else { return nil }
        let numbers = pieces.dropLast().map { Int($0) }
        guard numbers.allSatisfy({ $0 != nil }) else { return nil }
        let hours = pieces.count == 3 ? numbers[0]! : 0
        let minutes = numbers.last!!
        return ((hours * 60 + minutes) * 60 + s) * 1000 + ms
    }

    /// Tags dropped, as Muxscope drops them from what it keeps.
    static func untagged(_ text: String) -> String {
        // Most lines have no tag: no regular expression for those.
        text.contains("<") ? text.replacingOccurrences(of: "<[^>]*>", with: "", options: .regularExpression) : text
    }

    static func unescape(_ text: String) -> String {
        text.replacingOccurrences(of: "&lt;", with: "<").replacingOccurrences(of: "&gt;", with: ">")
            .replacingOccurrences(of: "&nbsp;", with: "\u{00A0}").replacingOccurrences(of: "&amp;", with: "&")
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
    }

    static func scalars(_ text: String) -> Int { text.unicodeScalars.count }

    /// Scalars per second of a cue; nil when it has no length or text.
    public static func rate(_ cue: Cue) -> Double? {
        guard cue.durationMs > 0, scalars(cue.text) > 0 else { return nil }
        return Double(scalars(cue.text)) / (Double(cue.durationMs) / 1000)
    }

    /// For a changed cue: its rate applied to the new text.
    public static func hint(_ cue: Cue, text: String) -> Hint? {
        guard let rate = rate(cue) else { return nil }
        let own = Double(cue.durationMs) / 1000
        let estimate = Double(scalars(text)) / rate
        return Hint(estimate: estimate, own: own, long: estimate > own * 1.2 + 0.3 + 1e-9)
    }

    /// For an added cue: the track's median rate; never long.
    public static func hint(added text: String, track cues: [Cue]) -> Hint? {
        let rates = cues.compactMap(rate).sorted()
        guard !rates.isEmpty else { return nil }
        let median = rates.count % 2 == 1 ? rates[rates.count / 2] : (rates[rates.count / 2 - 1] + rates[rates.count / 2]) / 2
        return Hint(estimate: Double(scalars(text)) / median, own: nil, long: false)
    }

    /// "≈ 3.4 s / 2.7 s", or "≈ 1.2 s" for an added cue.
    public static func text(_ hint: Hint) -> String {
        let estimate = String(format: "≈ %.1f s", hint.estimate)
        return hint.own.map { estimate + String(format: " / %.1f s", $0) } ?? estimate
    }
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
    public static func normalized(_ text: String) -> String {
        text.replacingOccurrences(of: "\r\n", with: "\n").split(separator: "\n", omittingEmptySubsequences: false)
            .map { $0.trimmingCharacters(in: .whitespaces) }.joined(separator: "\n").trimmingCharacters(in: .newlines)
    }

    /// The mark for what the owner did to a cue, or nil when it changes
    /// nothing: text edited back to what it was, with no note, is no mark;
    /// with a note it is a note alone.
    public static func mark(
        video: String, track: String, cue: Cue, edit: CueEdit?, text: String? = nil, note: String = "", spoken: Bool = false
    ) -> Mark? {
        let hasNote = !note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || spoken
        let time = MarkTime.segment(start: cue.startMs, end: cue.endMs)
        switch edit {
        case .change:
            let suggested = normalized(text ?? "")
            if suggested == normalized(cue.text) || suggested.isEmpty {
                return hasNote ? Mark(blob: video, note: note, time: time, cue: CueMark(track: track, cue: cue.number, edit: nil)) : nil
            }
            return Mark(blob: video, note: note, time: time, cue: CueMark(track: track, cue: cue.number, edit: .change, suggest: suggested))
        case .remove:
            return Mark(blob: video, note: note, time: time, cue: CueMark(track: track, cue: cue.number, edit: .remove))
        case .add:
            preconditionFailure("an added cue is made with `added`")
        case nil:
            return hasNote ? Mark(blob: video, note: note, time: time, cue: CueMark(track: track, cue: cue.number, edit: nil)) : nil
        }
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

    static let maxLines = 8

    /// A suggestion as Muxscope takes it.
    static func suggestionProblem(_ text: String?, number: Int) -> String? {
        guard let text, !text.isEmpty else { return "Mark \(number) needs the suggested wording." }
        if Mark.noteLength(text) > Mark.maxNote { return "Mark \(number)'s wording is longer than \(Mark.maxNote) characters." }
        if text.split(separator: "\n", omittingEmptySubsequences: false).count > maxLines {
            return "Mark \(number)'s wording is more than \(maxLines) lines."
        }
        if Mark.hasControl(text) { return "Mark \(number)'s wording has a control character." }
        return nil
    }

    /// One cue mark against its video's track and cues.
    static func problem(_ mark: Mark, _ cueMark: CueMark, on blob: Blob, cues: [Cue]?) -> String? {
        let number = mark.number
        guard blob.isVideo, blob.tracks.contains(where: { $0.id == cueMark.track }) else {
            return "Mark \(number) is on subtitles that are gone."
        }
        if mark.region != nil { return "Mark \(number): a cue mark has no place on the picture." }
        guard let cues else { return "Mark \(number)'s subtitles haven't loaded yet." }
        if cueMark.edit == .add {
            guard (0...cues.count).contains(cueMark.cue), case .at(let at) = mark.time else {
                return "Mark \(number) adds a cue at no time."
            }
            let earliest = cueMark.cue == 0 ? 0 : cues[cueMark.cue - 1].startMs
            if at < earliest || at > (blob.durationMs ?? .max) { return "Mark \(number) adds a cue outside the video." }
            return suggestionProblem(cueMark.suggest, number: number)
        }
        guard (1...max(cues.count, 1)).contains(cueMark.cue), cueMark.cue <= cues.count else {
            return "Mark \(number) is on a cue that isn't there."
        }
        let cue = cues[cueMark.cue - 1]
        guard mark.time == .segment(start: cue.startMs, end: cue.endMs) else { return "Mark \(number) has its cue's times wrong." }
        switch cueMark.edit {
        case .change:
            if let problem = suggestionProblem(cueMark.suggest, number: number) { return problem }
            if normalized(cueMark.suggest ?? "") == normalized(cue.text) { return "Mark \(number): that cue already says this." }
        case .remove:
            if cueMark.suggest != nil { return "Mark \(number) removes a cue and suggests wording." }
        case nil:
            if mark.note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, mark.voice == nil {
                return "Mark \(number) needs a note."
            }
        case .add: break
        }
        return nil
    }

    /// Across the send: one change, remove, or note per track and cue, and the size Muxscope takes.
    static func problem(_ marks: [Mark], media: [Blob], cues: [String: [Cue]]) -> String? {
        var seen: Set<String> = []
        for mark in marks {
            guard let cue = mark.cue, cue.edit != .add else { continue }
            let key = "\(mark.blob) \(cue.track) \(cue.cue)"
            if !seen.insert(key).inserted { return "Mark \(mark.number) is a second mark on the same cue." }
        }
        if renderedBytes(marks, media: media, cues: cues) > maxBytes { return "Too much for one message; send fewer marks." }
        return nil
    }

    /// What Muxscope takes of the marks' typed parts: 48 KiB.
    public static let maxBytes = 48 * 1024

    /// A generous estimate of the marks block Muxscope renders from the typed
    /// parts: each mark's line and notes, a cue's current and suggested text
    /// as JSON strings, and each item's and track's header.
    public static func renderedBytes(_ marks: [Mark], media: [Blob], cues: [String: [Cue]]) -> Int {
        func quoted(_ text: String) -> Int {
            ((try? JSONEncoder().encode(text)).map(\.count) ?? text.utf8.count * 6) + 16
        }
        var bytes = 700
        for blob in Set(marks.map(\.blob)) { bytes += 400 + (media.first { $0.id == blob }?.fileName?.utf8.count ?? 0) * 2 }
        for track in Set(marks.compactMap(\.cue?.track)) {
            let subtitle = media.lazy.compactMap { $0.subtitles?.first { $0.id == track } }.first
            bytes += 500 + ((subtitle?.label.utf8.count ?? 0) + (subtitle?.fileName.utf8.count ?? 0)) * 3
        }
        for mark in marks {
            bytes += 260 + quoted(mark.note)
            guard let cue = mark.cue else { continue }
            let subtitle = media.lazy.compactMap { $0.subtitles?.first { $0.id == cue.track } }.first
            bytes += ((subtitle?.label.utf8.count ?? 0) + (subtitle?.fileName.utf8.count ?? 0)) * 2
            if let suggest = cue.suggest { bytes += quoted(suggest) }
            if cue.edit != .add, let text = cues[cue.track]?.first(where: { $0.number == cue.cue })?.text { bytes += quoted(text) }
        }
        return bytes
    }
}
