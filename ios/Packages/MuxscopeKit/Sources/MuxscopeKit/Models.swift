import Foundation

extension Message {
    /// An owner prompt from transcript history that still carries the file
    /// delivery notes Muxscope adds for agents, as older servers sent it.
    var isDeliveryFraming: Bool {
        isHistory && from == .owner
            && text.contains("Messaging photo delivered as a private local image file")
    }
}

public enum AgentState: String, Codable, Sendable, CaseIterable {
    case running, idle, question, approval, unknown, exited

    /// Approval and questions need the owner; they sort and badge first.
    public var needsAttention: Bool { self == .approval || self == .question }

    public var label: String {
        switch self {
        case .running: return "Running"
        case .idle: return "Ready"
        case .question: return "Question waiting"
        case .approval: return "Approval required"
        case .unknown: return "Unknown"
        case .exited: return "Exited"
        }
    }
}

public struct ProjectGroup: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

public struct Topic: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var state: AgentState
    public var group: String?
    public var master: Bool
    /// The newest message read on any device.
    public var read: UInt64
    public var createdMs: Int64

    public init(
        id: String, name: String, state: AgentState = .unknown, group: String? = nil,
        master: Bool = false, read: UInt64 = 0, createdMs: Int64 = 0
    ) {
        self.id = id
        self.name = name
        self.state = state
        self.group = group
        self.master = master
        self.read = read
        self.createdMs = createdMs
    }

    /// The title without the project prefix the server adds for grouped topics.
    public func title(in project: String?) -> String {
        // Private-use icons (Nerd Font glyphs from terminal titles) have no glyph on iOS.
        let visible = String(String.UnicodeScalarView(name.unicodeScalars.filter { !Self.isPrivateUse($0) }))
        var title = Substring(visible.trimmingCharacters(in: .whitespaces))
        if let project, title.hasPrefix(project + " / ") {
            title = title.dropFirst(project.count + 3)
        }
        // Provider terminal-title markers (Claude's ✳ and spinner frames) are not part of the name.
        while let first = title.unicodeScalars.first, Self.isTitleMarker(first),
            title.dropFirst().first == " "
        {
            title = title.dropFirst(2)
        }
        title = title.drop(while: { $0 == " " })
        return title.isEmpty ? name : String(title)
    }

    static func isPrivateUse(_ scalar: Unicode.Scalar) -> Bool {
        (0xE000...0xF8FF).contains(scalar.value) || scalar.value >= 0xF0000
    }

    static func isTitleMarker(_ scalar: Unicode.Scalar) -> Bool {
        (0x2800...0x28FF).contains(scalar.value) || "✳✱✶✻✽*·•".unicodeScalars.contains(scalar)
    }

    init?(json: JSON) {
        guard let id = json["id"].string, let name = json["name"].string else { return nil }
        self.init(
            id: id, name: name, state: AgentState(rawValue: json["state"].string ?? "") ?? .unknown,
            group: json["group"].string, master: json["master"].bool ?? (name == "Master"),
            read: UInt64(json["read"].id ?? "0") ?? 0,
            createdMs: Int64(json["created_ms"].number ?? 0))
    }
}

public enum MessageKind: String, Codable, Sendable {
    case text, image, audio, voice, document, album
}

public enum MessageFormat: String, Codable, Sendable {
    case plain, markdown, question, progress, styled
}

public enum Outcome: String, Codable, Sendable {
    case accepted, rejected
}

public struct Blob: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var mime: String
    public var size: Int
    public var width: Int?
    public var height: Int?
    public var fileName: String?
    public var duration: Int?

    public init(
        id: String, mime: String, size: Int, width: Int? = nil, height: Int? = nil,
        fileName: String? = nil, duration: Int? = nil
    ) {
        self.id = id
        self.mime = mime
        self.size = size
        self.width = width
        self.height = height
        self.fileName = fileName
        self.duration = duration
    }

    init?(json: JSON) {
        guard let id = json["id"].string else { return nil }
        self.init(
            id: id, mime: json["mime"].string ?? "application/octet-stream",
            size: json["size"].int ?? 0, width: json["width"].int.flatMap { $0 > 0 ? $0 : nil },
            height: json["height"].int.flatMap { $0 > 0 ? $0 : nil },
            fileName: json["file_name"].string, duration: json["duration"].int)
    }

    public var aspectRatio: Double? {
        guard let width, let height, width > 0, height > 0 else { return nil }
        return Double(width) / Double(height)
    }
}

public struct Choice: Codable, Equatable, Sendable, Hashable {
    public var text: String
    public var data: String

    public init(text: String, data: String) {
        self.text = text
        self.data = data
    }
}

/// Literal text with bold UTF-16 ranges.
public struct Styled: Codable, Equatable, Sendable {
    public var text: String
    public var bold: [[Int]]

    public init(text: String, bold: [[Int]] = []) {
        self.text = text
        self.bold = bold
    }

    init?(json: JSON) {
        guard let text = json["text"].string else { return nil }
        self.init(text: text, bold: Message.ranges(json["bold"]))
    }
}

public enum Sender: String, Codable, Sendable {
    case agent, owner
}

/// Local delivery progress for the owner's own messages.
public enum Delivery: String, Codable, Sendable {
    case sending, queued, delivered, accepted, rejected, failed
}

public struct Message: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var topic: String?
    public var from: Sender
    public var ts: Int64
    public var kind: MessageKind
    public var text: String
    public var format: MessageFormat
    public var bold: [[Int]]
    public var footer: Styled?
    public var buttons: [[Choice]]
    public var replyPrompt: Bool
    public var replyTo: String?
    public var blobs: [Blob]
    public var clientId: String?
    public var edited: Int64?
    public var delivery: Delivery?
    public var error: String?
    /// Read back from the agent's transcript: never unread, and a live copy wins.
    public var history: Bool?
    /// What an owner voice note said, once transcribed and submitted.
    public var transcript: String?

    public var isHistory: Bool { history == true }

    /// How the chat shows this message. Progress whose text marks separate
    /// responses (U+2029) becomes one agent message per response, like the
    /// agent's own interface, followed by the progress status and plan.
    public var displayed: [Message] {
        guard format == .progress, text.contains("\u{2029}") else { return [self] }
        var shown: [Message] = []
        for (index, part) in text.components(separatedBy: "\u{2029}").enumerated() {
            let part = part.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !part.isEmpty else { continue }
            var response = self
            response.id = "\(id)~\(index)"
            response.text = part
            response.format = .markdown
            response.footer = nil
            response.buttons = []
            shown.append(response)
        }
        var status = self
        status.text = ""
        shown.append(status)
        return shown
    }

    /// Web links in the text, Markdown or bare, in order and without repeats.
    public var links: [URL] {
        var found: [URL] = []
        let markdown = try? NSRegularExpression(pattern: #"\]\((<?)([^)\s>]+)>?\)"#)
        let range = NSRange(text.startIndex..., in: text)
        for match in markdown?.matches(in: text, range: range) ?? [] {
            if let target = Range(match.range(at: 2), in: text), let url = URL(string: String(text[target])),
                ["http", "https"].contains(url.scheme?.lowercased() ?? "")
            {
                found.append(url)
            }
        }
        let bare = try? NSRegularExpression(pattern: #"https?://[^\s<>()\[\]"']+"#, options: .caseInsensitive)
        for match in bare?.matches(in: text, range: range) ?? [] {
            guard let target = Range(match.range, in: text) else { continue }
            // Sentence punctuation after a link is not part of it.
            let raw = String(text[target]).trimmingCharacters(in: CharacterSet(charactersIn: ".,;:!?"))
            if let url = URL(string: raw) { found.append(url) }
        }
        var seen = Set<String>()
        return found.filter { seen.insert($0.absoluteString).inserted }
    }

    /// Images alone, with nothing else to show.
    public var isImagesOnly: Bool {
        (kind == .image || kind == .album) && text.isEmpty && buttons.isEmpty && replyTo == nil
            && !images.isEmpty && images.count == blobs.count
    }

    public var images: [Blob] { blobs.filter { $0.mime.hasPrefix("image/") } }

    /// Runs of image-only messages from one sender become one album, so
    /// photos sent one after another share a single block. Anything else in
    /// between starts a new block.
    public static func groupingImages(_ messages: [Message]) -> [Message] {
        var grouped: [Message] = []
        for message in messages {
            if message.isImagesOnly, let last = grouped.last, last.isImagesOnly, last.from == message.from,
                last.delivery == nil, message.delivery == nil
            {
                var album = last
                album.kind = .album
                album.blobs += message.blobs
                album.ts = message.ts
                grouped[grouped.count - 1] = album
            } else {
                grouped.append(message)
            }
        }
        return grouped
    }

    /// The status and plan that remain of progress once its responses are shown.
    public var isStatus: Bool { format == .progress && text.isEmpty }

    public init(
        id: String, topic: String?, from: Sender, ts: Int64, kind: MessageKind = .text,
        text: String, format: MessageFormat = .plain, bold: [[Int]] = [], footer: Styled? = nil,
        buttons: [[Choice]] = [], replyPrompt: Bool = false, replyTo: String? = nil,
        blobs: [Blob] = [], clientId: String? = nil, edited: Int64? = nil,
        delivery: Delivery? = nil, error: String? = nil, history: Bool? = nil, transcript: String? = nil
    ) {
        self.id = id
        self.topic = topic
        self.from = from
        self.ts = ts
        self.kind = kind
        self.text = text
        self.format = format
        self.bold = bold
        self.footer = footer
        self.buttons = buttons
        self.replyPrompt = replyPrompt
        self.replyTo = replyTo
        self.blobs = blobs
        self.clientId = clientId
        self.edited = edited
        self.delivery = delivery
        self.error = error
        self.history = history
        self.transcript = transcript
    }

    static func ranges(_ json: JSON) -> [[Int]] {
        (json.array ?? []).compactMap { pair in
            guard let start = pair[0].int, let end = pair[1].int, end > start else { return nil }
            return [start, end]
        }
    }

    public init?(json: JSON) {
        guard let id = json["id"].id, let from = Sender(rawValue: json["from"].string ?? "")
        else { return nil }
        var blobs = (json["blobs"].array ?? []).compactMap(Blob.init(json:))
        if let blob = Blob(json: json["blob"]) { blobs.insert(blob, at: 0) }
        let buttons: [[Choice]] = (json["buttons"].array ?? []).map { row in
            (row.array ?? []).compactMap { button in
                guard let text = button["text"].string, let data = button["data"].string else {
                    return nil
                }
                return Choice(text: text, data: data)
            }
        }
        var delivery: Delivery?
        switch json["outcome"].string {
        case "accepted": delivery = .accepted
        case "rejected": delivery = .rejected
        default: delivery = from == .owner && json["history"].bool != true ? .queued : nil
        }
        self.init(
            id: id, topic: json["topic"].string, from: from,
            ts: Int64(json["ts"].number ?? 0),
            kind: MessageKind(rawValue: json["kind"].string ?? "") ?? .text,
            text: json["text"].string ?? "",
            format: MessageFormat(rawValue: json["format"].string ?? "") ?? .plain,
            bold: Message.ranges(json["bold"]), footer: Styled(json: json["footer"]),
            buttons: buttons.filter { !$0.isEmpty }, replyPrompt: json["reply_prompt"].bool ?? false,
            replyTo: json["reply_to"].id, blobs: blobs, clientId: json["client_id"].string,
            edited: json["edited"].number.map { Int64($0) }, delivery: delivery,
            history: json["history"].bool == true ? true : nil, transcript: json["transcript"].string)
    }

    public var numericId: UInt64 { UInt64(id) ?? 0 }

    public var date: Date { Date(timeIntervalSince1970: TimeInterval(ts) / 1000) }

    /// A one-line preview for lists and notifications.
    public var preview: String {
        switch kind {
        case .image: return text.isEmpty ? "Photo" : "Photo · \(text)"
        case .album: return text.isEmpty ? "\(blobs.count) attachments" : text
        case .audio: return "Spoken reply"
        case .voice: return transcript.map { "🎤 \($0)" } ?? "Voice message"
        case .document: return blobs.first?.fileName ?? "Document"
        case .text:
            let line = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
            return line.replacingOccurrences(of: "**", with: "")
                .replacingOccurrences(of: "`", with: "")
                .trimmingCharacters(in: .whitespaces)
        }
    }

    public var hasChoices: Bool { !buttons.isEmpty }

    /// A text message without text, media, or buttons.
    public var isBlank: Bool {
        kind == .text && text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && blobs.isEmpty
            && buttons.isEmpty && footer == nil
    }
}
