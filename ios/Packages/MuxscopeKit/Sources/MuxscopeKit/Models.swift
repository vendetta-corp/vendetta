import Foundation

// Local views of the app protocol's generated wire types (Wire.swift).

public enum AgentState: String, Codable, Sendable, CaseIterable {
    case running, idle, question, approval, starting, unknown, exited

    /// Approval and questions need the owner; they sort and badge first.
    public var needsAttention: Bool { self == .approval || self == .question }

    public init(_ wire: WireTopicState) {
        self = AgentState(rawValue: wire.rawValue) ?? .unknown
    }

    public var label: String {
        switch self {
        case .running: return "Running"
        case .idle: return "Ready"
        case .question: return "Question waiting"
        case .approval: return "Approval required"
        case .starting: return "Starting…"
        case .unknown: return "Unknown"
        case .exited: return "Exited"
        }
    }
}

public struct ProjectGroup: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var name: String
    /// A project another person shares: their display name. Its own group,
    /// never merged into one of this person's.
    public var sharedBy: String?
    /// The project's machine, when it is a container project.
    public var machine: WireAgentMachine?

    public init(id: String, name: String, sharedBy: String? = nil, machine: WireAgentMachine? = nil) {
        self.id = id
        self.name = name
        self.sharedBy = sharedBy
        self.machine = machine
    }

    public init(wire: WireGroup) {
        self.init(id: wire.id, name: wire.name, sharedBy: wire.shared_by, machine: wire.machine)
    }

    enum CodingKeys: String, CodingKey {
        case id, name, sharedBy, machine
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            id: try values.decode(String.self, forKey: .id), name: try values.decode(String.self, forKey: .name),
            sharedBy: try values.decodeIfPresent(String.self, forKey: .sharedBy),
            machine: try? values.decodeIfPresent(WireAgentMachine.self, forKey: .machine))
    }
}

/// The picture the owner gave a chat, shown in place of its initials.
public enum ChatPicture: Codable, Equatable, Sendable {
    case emoji(String)
    /// A blob ID: a square image the server keeps.
    case image(String)

    public init?(wire: WireAvatar?) {
        if let emoji = wire?.emoji {
            self = .emoji(emoji)
        } else if let image = wire?.image {
            self = .image(image)
        } else {
            return nil
        }
    }
}

/// A tool call of the running agent, as Claude Code shows it: `⏺ Bash(cargo test)`.
public struct ToolCall: Equatable, Hashable, Sendable {
    public var name: String
    /// Its most telling input, on one line.
    public var detail: String?
    /// Its result arrived: no call is open, and this was the turn's newest.
    public var done: Bool

    public init(name: String, detail: String? = nil, done: Bool = false) {
        self.name = name
        self.detail = detail
        self.done = done
    }

    init(wire: WireToolCall) {
        // A blank summary is none: the line reads "AskUserQuestion, done", never " , done".
        let detail = wire.detail?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.init(name: wire.name, detail: detail?.isEmpty == false ? detail : nil, done: wire.done == true)
    }
}

/// A page pinned to a chat, as its file now is.
public struct PagePin: Codable, Equatable, Hashable, Sendable, Identifiable {
    /// The page's file name without `.html`; it stays as the agent rewrites the page.
    public var page: String
    /// Its `<title>`, or its file name made readable.
    public var title: String
    /// The blob ID `fetch` returns the page's current content for.
    public var blob: String

    public var id: String { page }

    public init(page: String, title: String, blob: String) {
        self.page = page
        self.title = title
        self.blob = blob
    }

    init(wire: WirePin) {
        self.init(page: wire.page, title: wire.title, blob: wire.blob)
    }
}

public struct Topic: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    /// The agent's name, without status symbols, icons, or the project.
    public var title: String
    public var state: AgentState
    public var group: String?
    public var master: Bool
    /// The agent manages a team: the chats whose `managers` name it.
    public var manager: Bool
    /// The chats of the managers whose teams the agent is in, oldest first.
    public var managers: [String]
    /// The newest message read on any device.
    public var read: UInt64
    public var createdMs: Int64
    public var picture: ChatPicture?
    /// The tool calls the running agent has started and not yet finished,
    /// oldest first, or with none open the turn's newest, done: live state,
    /// never saved.
    public var tools: [ToolCall] = []
    /// The pages pinned to the chat, in the order they were pinned; the last is the newest.
    public var pins: [PagePin] = []
    /// The agent is muted: its chat still updates and counts unread, but
    /// nothing about it notifies the owner except its alerts.
    public var muted = false
    /// The owner keeps the conversation: auto-delete never removes it.
    public var kept = false
    /// The conversation goes once idle for the server's `ephemeral_after_ms`;
    /// keeping it ends that.
    public var ephemeral = false
    /// The agent's Claude session reloads for new tools the admin shared once it
    /// is idle; it is working, asking, or waiting on approval now. Live state,
    /// never saved.
    public var reloadPending = false
    /// When auto-delete will remove this stopped conversation, only while it
    /// is exited, not kept, and would be; or, for an ephemeral one, live or
    /// stopped, when it goes while it stays idle.
    public var deletesMs: Int64?
    /// The project machine the agent runs in; nil for the computer's own.
    public var machine: WireAgentMachine?
    /// The project file that declares the agent: always running, paused by a stop.
    public var declared: WireDeclared?
    /// Another person shares this chat: who, in what role, and whether their
    /// Muxscope answers. Nil for this person's own.
    public var shared: WireSharedFrom?
    /// Whom this person shares the chat with, its project's shares included.
    public var shares: [WireShareTo] = []

    enum CodingKeys: String, CodingKey {
        case id, title, state, group, master, manager, managers, read, createdMs, picture, pins, muted, kept, ephemeral, deletesMs
        case machine, declared, shared, shares
    }

    public init(
        id: String, title: String, state: AgentState = .unknown, group: String? = nil,
        master: Bool = false, manager: Bool = false, managers: [String] = [], read: UInt64 = 0, createdMs: Int64 = 0,
        picture: ChatPicture? = nil, tools: [ToolCall] = [], pins: [PagePin] = [], muted: Bool = false,
        kept: Bool = false, ephemeral: Bool = false, reloadPending: Bool = false, deletesMs: Int64? = nil, machine: WireAgentMachine? = nil, declared: WireDeclared? = nil,
        shared: WireSharedFrom? = nil, shares: [WireShareTo] = []
    ) {
        self.id = id
        self.title = title
        self.state = state
        self.group = group
        self.master = master
        self.manager = manager
        self.managers = managers
        self.read = read
        self.createdMs = createdMs
        self.picture = picture
        self.tools = tools
        self.pins = pins
        self.muted = muted
        self.kept = kept
        self.ephemeral = ephemeral && !kept
        self.reloadPending = reloadPending
        self.deletesMs = (state == .exited || self.ephemeral) && !kept ? deletesMs : nil
        self.machine = machine
        self.declared = declared
        self.shared = shared
        self.shares = shares
    }

    public init(wire: WireTopic) {
        self.init(
            id: wire.id, title: wire.title, state: AgentState(wire.state), group: wire.group,
            master: wire.master, manager: wire.manager, managers: wire.managers ?? [], read: UInt64(wire.read) ?? 0,
            createdMs: wire.created_ms,
            picture: ChatPicture(wire: wire.avatar), tools: (wire.tools ?? []).map(ToolCall.init(wire:)),
            pins: (wire.pins ?? []).map(PagePin.init(wire:)), muted: wire.muted, kept: wire.kept, ephemeral: wire.ephemeral,
            reloadPending: wire.reload_pending, deletesMs: wire.deletes_ms, machine: wire.machine, declared: wire.declared, shared: wire.shared,
            shares: wire.shares ?? [])
    }

    /// Saved chats keep their pins and teams, so a resumed connection, which
    /// sends no topics, still shows them; a chat saved without them has none.
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            id: try values.decode(String.self, forKey: .id), title: try values.decode(String.self, forKey: .title),
            state: try values.decode(AgentState.self, forKey: .state),
            group: try values.decodeIfPresent(String.self, forKey: .group),
            master: try values.decode(Bool.self, forKey: .master),
            manager: try values.decodeIfPresent(Bool.self, forKey: .manager) ?? false,
            managers: try values.decodeIfPresent([String].self, forKey: .managers) ?? [],
            read: try values.decode(UInt64.self, forKey: .read),
            createdMs: try values.decode(Int64.self, forKey: .createdMs),
            picture: try values.decodeIfPresent(ChatPicture.self, forKey: .picture),
            pins: try values.decodeIfPresent([PagePin].self, forKey: .pins) ?? [],
            muted: try values.decodeIfPresent(Bool.self, forKey: .muted) ?? false,
            kept: try values.decodeIfPresent(Bool.self, forKey: .kept) ?? false,
            ephemeral: try values.decodeIfPresent(Bool.self, forKey: .ephemeral) ?? false,
            deletesMs: try values.decodeIfPresent(Int64.self, forKey: .deletesMs),
            machine: try? values.decodeIfPresent(WireAgentMachine.self, forKey: .machine),
            declared: try? values.decodeIfPresent(WireDeclared.self, forKey: .declared),
            shared: try? values.decodeIfPresent(WireSharedFrom.self, forKey: .shared),
            shares: (try? values.decodeIfPresent([WireShareTo].self, forKey: .shares)) ?? [])
    }

    /// The newest call in flight while the agent runs, and how many others are;
    /// with none open, the turn's newest, done, alone.
    public var currentTool: (call: ToolCall, others: Int)? {
        let open = tools.filter { !$0.done }
        guard state == .running, let call = open.last ?? tools.last else { return nil }
        return (call, max(0, open.count - 1))
    }

    /// The pin of the page a blob holds: the same blob, or a later version of
    /// the same page file.
    public func pin(for blob: Blob) -> PagePin? {
        pins.first { $0.blob == blob.id || (blob.pageName != nil && $0.page == blob.pageName) }
    }
}

/// An agent's countdown to an alert, as `muxscope timer` sets it.
public struct AgentTimer: Codable, Equatable, Sendable {
    public enum State: String, Codable, Sendable {
        case running, done, cancelled
    }

    /// The alert's ID, which cancelling names.
    public var id: String
    /// When it rings, in milliseconds.
    public var endsMs: Int64
    public var state: State

    public init(id: String, endsMs: Int64, state: State) {
        self.id = id
        self.endsMs = endsMs
        self.state = state
    }

    init(wire: WireTimer) {
        self.init(id: wire.id, endsMs: wire.ends_ms, state: State(rawValue: wire.state.rawValue) ?? .running)
    }

    public var ends: Date { Date(timeIntervalSince1970: TimeInterval(endsMs) / 1000) }

    /// Whole seconds left at `now`, rounded up, so it reads 0:00 only once due.
    public func remaining(at now: Date) -> Int {
        max(0, Int(ends.timeIntervalSince(now).rounded(.up)))
    }

    /// How much of the countdown has passed at `now`, from 0 to 1, for one
    /// that started at `start`.
    public func elapsed(at now: Date, since start: Date) -> Double {
        let total = ends.timeIntervalSince(start)
        guard total > 0 else { return 1 }
        return min(1, max(0, now.timeIntervalSince(start) / total))
    }

    /// `m:ss`, or `h:mm:ss` from an hour.
    public static func clock(_ seconds: Int) -> String { timerClock(seconds: Int64(seconds)) }

    /// The widest the clock gets counting down from `seconds`, in digits that
    /// share one width, so it can hold its width while it ticks.
    public static func widest(_ seconds: Int) -> String { timerWidest(seconds: Int64(seconds)) }
}

/// The sounds an agent's alert can make.
public enum AlertSound: String, Codable, Sendable, CaseIterable {
    case ping, chime, bell, alarm

    public init(_ wire: WireAlertSound) {
        self = AlertSound(rawValue: wire.rawValue) ?? .ping
    }

    /// The bundled sound's name without its `.wav`, as the server's push names it.
    public var file: String { "alert-\(rawValue)" }

    public var label: String { rawValue.prefix(1).uppercased() + rawValue.dropFirst() }
}

public enum MessageKind: String, Codable, Sendable {
    /// `audio` is an agent's audio file, streamed through `media`; `speech`
    /// is the spoken reply, fetched as before.
    case text, image, video, audio, speech, voice, document, album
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
    /// A video's or audio file's length.
    public var durationMs: Int?
    /// A video's timed text tracks, in link order.
    public var subtitles: [Subtitle]?

    public init(
        id: String, mime: String, size: Int, width: Int? = nil, height: Int? = nil,
        fileName: String? = nil, duration: Int? = nil, durationMs: Int? = nil, subtitles: [Subtitle]? = nil
    ) {
        self.subtitles = subtitles
        self.id = id
        self.mime = mime
        self.size = size
        self.width = width
        self.height = height
        self.fileName = fileName
        self.duration = duration
        self.durationMs = durationMs
    }

    init(wire: WireBlobRef) {
        self.init(
            id: wire.id, mime: wire.mime, size: Int(wire.size), width: wire.width.map(Int.init),
            height: wire.height.map(Int.init), fileName: wire.file_name, duration: wire.duration.map(Int.init),
            durationMs: wire.duration_ms.map(Int.init), subtitles: wire.subtitles.map { $0.map(Subtitle.init(wire:)) })
    }

    /// Its tracks still kept, with cues to show, each once: a track is named
    /// by its content, so one file listed twice is one track.
    public var tracks: [Subtitle] {
        var seen: Set<String> = []
        return (subtitles ?? []).filter { $0.cues > 0 && seen.insert($0.id).inserted }
    }

    public var aspectRatio: Double? {
        guard let width, let height, width > 0, height > 0 else { return nil }
        return Double(width) / Double(height)
    }

    public var isImage: Bool { mime.hasPrefix("image/") }
    public var isVideo: Bool { mime.hasPrefix("video/") }
    /// A photo or video: what the viewer and gallery show.
    public var isMedia: Bool { isImage || isVideo }
    /// An agent's audio file Muxscope keeps, not a voice note or spoken reply.
    public var isAudioFile: Bool { mime.hasPrefix("audio/") && id.hasPrefix("m-") }
    /// What marks can go on: a photo, a video, or an audio file.
    public var isMarkable: Bool { isMedia || isAudioFile }
    /// Listed but no longer kept by Muxscope.
    public var isGone: Bool { size == 0 }

    /// An interactive page an agent linked.
    public var isPage: Bool { mime == "text/html" }

    /// A page's file name without `.html`, as pins name it.
    public var pageName: String? {
        guard isPage, let fileName, !fileName.isEmpty else { return nil }
        return fileName.hasSuffix(".html") ? String(fileName.dropLast(5)) : fileName
    }
}

public struct Choice: Codable, Equatable, Sendable, Hashable {
    public var text: String
    public var data: String
    /// Confirms something irreversible, or backs out.
    public var role: WireButtonRole?

    public init(text: String, data: String, role: WireButtonRole? = nil) {
        self.text = text
        self.data = data
        self.role = role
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

    init(wire: WireStyled) {
        self.init(text: wire.text, bold: (wire.bold ?? []).map { $0.map(Int.init) })
    }
}

public enum Sender: String, Codable, Sendable {
    case agent, owner
}

/// Local delivery progress for the owner's own messages.
public enum Delivery: String, Codable, Sendable {
    case sending, queued, delivered, accepted, rejected, failed
}

/// A chat row: one message, or a run of in-between responses shown folded.
public enum ChatRow: Equatable, Sendable, Identifiable {
    case message(Message)
    case responses([Message])

    public var id: String {
        switch self {
        case .message(let message): message.id
        case .responses(let run): "responses-\(run[0].id)"
        }
    }

    public var isFolded: Bool {
        if case .responses = self { true } else { false }
    }

    /// The messages it shows, oldest first.
    public var messages: [Message] {
        switch self {
        case .message(let message): [message]
        case .responses(let run): run
        }
    }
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
    /// What became of an accepted owner prompt, as the server knows it:
    /// waiting, read, or dropped; nil when untracked or no longer known.
    public var receipt: WireReceipt?
    public var error: String?
    /// Why the worker refused this owner message, once it says: only while
    /// `rejected`, several reasons one per line.
    public var reason: String?
    /// Why the worker refused the send for a project machine; `error` is its
    /// sentence. Such a message was never delivered and is not sent again.
    public var refusal: WireRefusal?
    /// Read back from the agent's transcript: never unread, and a live copy wins.
    public var history: Bool?
    /// What an owner voice note said, once transcribed and submitted.
    public var transcript: String?
    /// The owner interrupted the agent's turn from an app after this message,
    /// then the chat's newest: every device marks it, history included.
    public var interrupted: Bool?
    /// Each separate agent response of a running turn.
    public var responses: [String]?
    /// Which `responses` are the agent's thinking, by index.
    public var thinking: [Int]?
    /// One response that is the agent's thinking, as `displayed` shows it.
    public var isThinking: Bool?
    /// The agent's todo list during a turn.
    public var plan: WirePlan?
    /// A question menu as a card.
    public var question: WireQuestion?
    /// On the receipt of an answer the agent took: each question with what
    /// was picked or typed, or that it was cancelled. Its text says the same.
    public var answered: WireAnswered?
    /// A permission dialog, on the message holding its buttons: the call
    /// it asks about, and how it ended.
    public var approval: WireApproval?
    /// Web links in the text.
    public var links: [String]?
    /// Content keys: a history message sharing one with a live message is the same message.
    public var same: [String]?
    /// One response of a running turn, as `displayed` shows it.
    public var step: Bool?
    /// An agent's alert, with the sound it makes.
    public var alert: AlertSound?
    /// The title of the page an owner message was sent from.
    public var page: String?
    /// An agent's countdown to the alert it ends with.
    public var timer: AgentTimer?
    /// On the first message of an agent's final reply: what a reference
    /// link to that reply names it by.
    public var anchor: String?
    /// The reference links in its text, in order and without repeats, each
    /// with the chat it names when the app has one.
    public var refs: [WireRef]?
    /// Who sent an owner-side message in the owner's place: another agent,
    /// Muxscope, a schedule, or dictation. Such a message is never the
    /// owner's own, so it has no delivery, receipt, or Resend.
    public var origin: WireOrigin?
    /// The owner's marks on the media of the message it replies to.
    public var marks: [Mark]?
    /// The media those marks are on, in first-mark order; not in the gallery.
    public var marked: [Blob]?
    /// The owner's voice on a marked send: a note per spoken mark, and the spoken reply.
    public var spoken: [Spoken]?
    /// The agents and tasks an owner message names, drawn as links: the kit
    /// takes the server's references block off its text.
    public var mentions: [MentionLink]?

    /// The message's revision, one more with each change; absent is 0. A
    /// `progress` event applies to the revision it names.
    public var rev: UInt64?
    public var revision: UInt64 { rev ?? 0 }

    /// Sent by the owner from this or another app, rather than in their place.
    public var isOwn: Bool { from == .owner && origin == nil }

    public var isHistory: Bool { history == true }

    /// How long after an alert was due it may still sound.
    public static let alertWindow: TimeInterval = 60

    /// The sound an agent's alert makes when it arrives live at `now`: within
    /// a minute of when it was due, a timer's end or else its time, never as
    /// transcript history.
    public func liveAlert(at now: Date) -> AlertSound? {
        guard from == .agent, !isHistory, let alert else { return nil }
        return now.timeIntervalSince(timer?.ends ?? date) <= Self.alertWindow ? alert : nil
    }

    /// Shown between a prompt and its final reply: a turn's response or live progress.
    public var isInBetween: Bool { step == true || (format == .progress && !text.isEmpty) }

    /// The agent's final reply, the one that notifies; only finals are Markdown.
    public var isFinal: Bool { from == .agent && format == .markdown && step != true }

    /// The prose an agent's text reads aloud, if any, derived when it is read:
    /// of its text, or of each response of a running turn.
    public var spokenText: String {
        guard from == .agent, kind == .text else { return "" }
        // Thinking is the agent's own, never read aloud.
        guard isThinking != true else { return "" }
        let parts = format == .progress ? spoken(responses ?? []) : [text]
        return parts.map(Speakable.text).filter { !$0.isEmpty }.joined(separator: " ")
    }

    /// Whether it may have prose to read aloud, without deriving it as
    /// `spokenText` does, for views that ask on every redraw.
    public var mayBeSpoken: Bool {
        guard from == .agent, kind == .text, isThinking != true else { return false }
        return format == .progress ? spoken(responses ?? []).contains { !$0.isEmpty } : !text.isEmpty
    }

    /// Responses without the agent's thinking.
    func spoken(_ parts: [String]) -> [String] {
        parts.enumerated().filter { thinking?.contains($0.offset) != true }.map(\.element)
    }

    public var webLinks: [URL] { (links ?? []).compactMap(URL.init(string:)) }

    /// The newest line it says, as plain text: what a working agent is on.
    public var latestLine: String {
        // Quoted reasoning counts too, without its quote marks.
        let lines = (responses?.last ?? text).split(whereSeparator: \.isNewline).map {
            $0.drop { $0 == ">" || $0 == " " }
        }
        let line = lines.last { !$0.isEmpty } ?? ""
        return Self.linkLabels(String(line)).replacingOccurrences(of: "**", with: "")
            .replacingOccurrences(of: "`", with: "")
            .trimmingCharacters(in: .whitespaces)
    }

    /// How the chat shows this message. Each response of a running turn
    /// becomes its own agent message, like the agent's own interface,
    /// followed by the progress status and plan.
    public var displayed: [Message] {
        guard let responses, !responses.isEmpty else { return [self] }
        var shown: [Message] = []
        for (index, part) in responses.enumerated() {
            var response = self
            response.id = "\(id)~\(index)"
            response.text = part
            response.format = .markdown
            response.responses = nil
            response.thinking = nil
            response.isThinking = thinking?.contains(index) == true ? true : nil
            response.plan = nil
            response.footer = nil
            response.buttons = []
            response.step = true
            // An interrupted turn is marked once, after its last response.
            response.interrupted = index == responses.count - 1 ? interrupted : nil
            shown.append(response)
        }
        var status = self
        status.text = ""
        status.responses = nil
        status.interrupted = nil
        shown.append(status)
        return shown
    }

    /// The shown messages an "Interrupted" mark goes under: each interrupted
    /// message's own place, or, for one not shown (the working line's status),
    /// the last shown message at or before it.
    public static func interruptedAt(all: [Message], shown: [Message]) -> Set<String> {
        var ids = Set<String>()
        for message in all where message.interrupted == true {
            if let at = shown.last(where: { $0.id == message.id || $0.ts <= message.ts }) { ids.insert(at.id) }
        }
        return ids
    }

    /// Images alone, with nothing else to show.
    public var isImagesOnly: Bool {
        (kind == .image || kind == .video || kind == .album) && text.isEmpty && buttons.isEmpty && replyTo == nil
            && !media.isEmpty && media.count == blobs.count
    }

    public var images: [Blob] { blobs.filter(\.isImage) }
    /// Its photos and videos, in order: what the gallery lists.
    public var media: [Blob] { blobs.filter(\.isMedia) }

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

    /// Runs of in-between responses fold into one row; everything else stays a message.
    public static func foldingResponses(_ messages: [Message]) -> [ChatRow] {
        var rows: [ChatRow] = []
        for message in messages {
            if message.isInBetween, case .responses(let run) = rows.last {
                rows[rows.count - 1] = .responses(run + [message])
            } else {
                rows.append(message.isInBetween ? .responses([message]) : .message(message))
            }
        }
        return rows
    }

    /// Where a chat showing its newest `rows` rows starts among `messages`:
    /// rows as the chat draws them, each run of in-between responses one row
    /// when `folding`, and what shows nothing (statuses, hidden thinking or
    /// tool calls) none. A run reaching past the start comes whole, and the
    /// start is 0 when nothing earlier would show.
    public static func windowStart(
        _ messages: [Message], rows: Int, showThinking: Bool, showToolCalls: Bool, folding: Bool
    ) -> Int {
        var counter = RowCounter(folding: folding)
        for index in messages.indices.reversed() {
            let shown = CollectionOfOne(messages[index]).displayed(showThinking: showThinking, showToolCalls: showToolCalls)
            for message in shown.reversed() { counter.add(message) }
            if counter.rows > rows { return index + 1 }
        }
        return 0
    }

    /// How many rows `messages` from `index` on draw, as `windowStart` counts them.
    public static func rowCount(
        _ messages: [Message], from index: Int, showThinking: Bool, showToolCalls: Bool, folding: Bool
    ) -> Int {
        var counter = RowCounter(folding: folding)
        for message in messages[min(max(0, index), messages.count)...]
            .displayed(showThinking: showThinking, showToolCalls: showToolCalls) { counter.add(message) }
        return counter.rows
    }

    /// Counts the rows shown messages draw, in either direction.
    private struct RowCounter {
        let folding: Bool
        var rows = 0
        var inRun = false

        mutating func add(_ message: Message) {
            if message.isStatus { return }
            let joins = folding && message.isInBetween
            if !(joins && inRun) { rows += 1 }
            inRun = joins
        }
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

    public init(wire: WireMessage) {
        let history = wire.history == true
        var delivery: Delivery?
        switch wire.outcome {
        case .accepted: delivery = .accepted
        case .rejected: delivery = .rejected
        case nil: delivery = wire.from == .owner && !history ? .queued : nil
        }
        self.init(
            id: wire.id, topic: wire.topic, from: Sender(rawValue: wire.from.rawValue) ?? .agent, ts: wire.ts,
            kind: MessageKind(rawValue: wire.kind.rawValue) ?? .text, text: wire.text,
            format: MessageFormat(rawValue: wire.format.rawValue) ?? .plain,
            bold: (wire.bold ?? []).map { $0.map(Int.init) }, footer: wire.footer.map(Styled.init(wire:)),
            buttons: (wire.buttons ?? []).map { $0.map { Choice(text: $0.text, data: $0.data, role: $0.role) } }
                .filter { !$0.isEmpty },
            replyPrompt: wire.reply_prompt ?? false, replyTo: wire.reply_to,
            blobs: (wire.blobs ?? []).map(Blob.init(wire:)), clientId: wire.client_id, edited: wire.edited,
            delivery: delivery, history: history ? true : nil, transcript: wire.transcript)
        responses = wire.responses
        thinking = wire.thinking?.map(Int.init)
        plan = wire.plan
        question = wire.question
        answered = wire.answered
        approval = wire.approval
        links = wire.links
        same = wire.same
        alert = wire.alert.map(AlertSound.init)
        page = wire.page
        timer = wire.timer.map(AgentTimer.init(wire:))
        marks = wire.marks.flatMap { $0.isEmpty ? nil : $0.map(Mark.init(wire:)) }
        marked = wire.marked.flatMap { $0.isEmpty ? nil : $0.map(Blob.init(wire:)) }
        spoken = wire.spoken.flatMap { $0.isEmpty ? nil : $0.map(Spoken.init(wire:)) }
        anchor = wire.anchor
        refs = wire.refs
        rev = wire.rev
        interrupted = wire.interrupted == true ? true : nil
        receipt = wire.receipt
        reason = delivery == .rejected ? wire.reason : nil
        if wire.from == .owner, let sender = wire.origin {
            // A prompt someone else sent is not the owner's to track.
            origin = WireOrigin(
                kind: sender.kind, name: sender.name.flatMap { $0.trimmingCharacters(in: .whitespaces).isEmpty ? nil : $0 },
                topic: sender.topic.flatMap { $0.isEmpty ? nil : $0 }, via: sender.via)
            self.delivery = nil
            receipt = nil
        }
        // As the kit's engine reads it: the references block off, each name a
        // link; Muxscope's prompts as Markdown, a team update in its shown form.
        if wire.from == .owner, let shown = MentionLink.shown(text) {
            text = shown.text
            mentions = shown.mentions.isEmpty ? nil : shown.mentions
        }
        if origin?.kind == .worker {
            format = .markdown
            if let shown = teamShown(text: text) { text = shown }
        }
    }

    /// Whether a send that failed or was refused offers Send again: never one
    /// the worker refused for a project machine, which says why instead.
    public var offersSendAgain: Bool {
        (delivery == .failed || delivery == .rejected) && refusal == nil
    }

    /// What sending a dropped prompt again sends, as a new message: its text,
    /// or a voice note's transcript; nil when there is none.
    public var resendText: String? {
        let text = kind == .voice ? transcript ?? "" : text
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    /// A message frame's payload, when it is one.
    public init?(json: JSON) {
        if let wire = try? json.decode(WireMessage.self) {
            self.init(wire: wire)
            return
        }
        // An origin of a kind this app does not know yet leaves the rest of the
        // message, shown as the owner's.
        guard case .object(var fields) = json, fields["origin"] != nil else { return nil }
        fields["origin"] = nil
        guard let wire = try? JSON.object(fields).decode(WireMessage.self) else { return nil }
        self.init(wire: wire)
    }

    public var numericId: UInt64 { UInt64(id) ?? 0 }

    public var date: Date { Date(timeIntervalSince1970: TimeInterval(ts) / 1000) }

    /// A one-line preview for lists and notifications.
    public var preview: String {
        switch kind {
        case .image: return text.isEmpty ? "Photo" : "Photo · \(text)"
        case .video: return text.isEmpty ? "Video" : "Video · \(text)"
        case .album: return text.isEmpty ? "\(blobs.count) attachments" : text
        case .speech: return "Spoken reply"
        case .audio: return blobs.first?.fileName ?? "Audio"
        case .voice: return transcript.map { "🎤 \($0)" } ?? "Voice message"
        case .document: return blobs.first?.fileName ?? "Document"
        case .text:
            // A turn's newest reply, never its thinking; one that has only
            // thought so far says so.
            if isThinking == true { return "Thinking…" }
            if text.isEmpty, let reply = spoken?.first(where: { $0.mark == nil }) {
                return reply.transcript.map { "🎤 \($0)" } ?? "Voice message"
            }
            if let marks, !marks.isEmpty, text.isEmpty { return marks.count == 1 ? "1 mark" : "\(marks.count) marks" }
            if alert != nil { return "🔔 \(text)" }
            if timer != nil { return "⏱ \(text)" }
            // Nor its tool calls: a turn that has only called tools previews nothing.
            let shown = responses.map { all in
                let said = spoken(all)
                if said.isEmpty { return "Thinking…" }
                return said.reversed().map(ToolCalls.without).first { !$0.trimmingCharacters(in: .whitespaces).isEmpty } ?? ""
            } ?? (format == .progress ? ToolCalls.without(text) : text)
            let line = shown.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
            return Self.linkLabels(line).replacingOccurrences(of: "**", with: "")
                .replacingOccurrences(of: "`", with: "")
                .trimmingCharacters(in: .whitespaces)
        }
    }

    /// Whether a message, or a turn, has said nothing but its thinking.
    public var onlyThought: Bool {
        kind == .text && (isThinking == true || responses.map { !$0.isEmpty && spoken($0).isEmpty } == true)
    }

    /// What a chat's row says under its title while the agent is in `state`:
    /// a turn that only thought reads "Thinking…" while the agent runs, and
    /// the agent's state once it stopped without a word, as after an interrupt.
    public func rowPreview(state: AgentState) -> String {
        if state != .running && onlyThought { return state.label }
        let shown = preview
        if !shown.isEmpty { return shown }
        // A turn that has only called tools says the newest call, without its mark.
        return ToolCalls.newest(in: responses.map { spoken($0).last ?? "" } ?? text) ?? ""
    }

    /// Markdown links as their labels, as a one-line preview shows them.
    static func linkLabels(_ text: String) -> String {
        guard text.contains("](") else { return text }
        return text.replacing(#/!?\[([^\]]*)\]\([^)\s]*\)/#) { String($0.output.1) }
    }

    public var hasChoices: Bool { !buttons.isEmpty }

    /// Whether text is all whitespace and newlines, as trimming them would
    /// leave nothing, checked up to its first other character, not copied.
    static func isSpace(_ text: String) -> Bool {
        text.unicodeScalars.allSatisfy(CharacterSet.whitespacesAndNewlines.contains)
    }

    /// A text message without text, media, or buttons; a timer or an alert
    /// shows without text.
    public var isBlank: Bool {
        kind == .text && Self.isSpace(text) && blobs.isEmpty
            && buttons.isEmpty && footer == nil && plan == nil && (responses ?? []).isEmpty && timer == nil
            && alert == nil && (marks ?? []).isEmpty && (spoken ?? []).isEmpty
    }
}

extension WireOrigin {
    /// A card's label: a lead, and the sender's name after it, which opens the
    /// sender's chat when it has one: "Team update", "From Review agent",
    /// "Schedule daily-seo", "Dictation".
    public var label: (lead: String, name: String?) {
        let label = originLabel(kind: kind.rawValue, name: name)
        return (label.lead, label.name)
    }

    /// The label as one line, for VoiceOver and quotes.
    public var title: String {
        let (lead, name) = label
        return name.map { "\(lead) \($0)" } ?? lead
    }
}
