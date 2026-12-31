import Foundation

// The chat state's copy of the Rust chat engine: what each engine call
// reports changed is taken into the `ChatState`, in place.

/// Holds the engine for `ChatState`, so a copy can tell whether it shares it.
final class EngineBox: @unchecked Sendable {
    let engine: ChatEngine

    init(_ engine: ChatEngine = ChatEngine()) {
        self.engine = engine
    }
}

/// What one change to the state touched, for the views that show it.
public struct Changes: Equatable, Sendable {
    /// Chats added, changed, or gone.
    public var topics: Set<String> = []
    public var groups = false
    public var queues = false
    /// `ChatState.unplaced` changed.
    public var unplaced = false
    /// A chat's Progress changed.
    public var progress = false
    /// The server's chat list changed.
    public var list = false
    /// The owner's pins changed.
    public var pins = false
    /// Chats, by key, whose messages changed.
    public var chats: Set<String> = []
    /// The server pushed every project file again.
    public var projectFiles = false

    public init() {}

    public var isEmpty: Bool { topics.isEmpty && !groups && !queues && !unplaced && !progress && !list && !pins && chats.isEmpty && !projectFiles }

    public mutating func formUnion(_ other: Changes) {
        topics.formUnion(other.topics)
        groups = groups || other.groups
        queues = queues || other.queues
        unplaced = unplaced || other.unplaced
        progress = progress || other.progress
        list = list || other.list
        pins = pins || other.pins
        chats.formUnion(other.chats)
        projectFiles = projectFiles || other.projectFiles
    }
}

private let encoder = JSONEncoder()

private func decoded<T: Decodable>(_ text: String?, as type: T.Type = T.self) -> T? {
    text.flatMap { try? JSON.parse($0).decode(T.self) }
}

func encoded(_ value: some Encodable) -> String? {
    (try? encoder.encode(value)).map { String(decoding: $0, as: UTF8.self) }
}

/// `body` of each item, on every core at once, in the items' order.
private func together<Item: Sendable, Result: Sendable>(_ items: [Item], _ body: @Sendable (Item) -> Result) -> [Result] {
    guard items.count > 1 else { return items.map(body) }
    var results = [Result?](repeating: nil, count: items.count)
    results.withUnsafeMutableBufferPointer { slots in
        nonisolated(unsafe) let slots = slots
        // Each turn writes its own slot.
        DispatchQueue.concurrentPerform(iterations: items.count) { slots[$0] = body(items[$0]) }
    }
    return results.map { $0! }
}

private func pairs(_ flat: [UInt32]) -> [[Int]] {
    stride(from: 0, to: flat.count - flat.count % 2, by: 2).map { [Int(flat[$0]), Int(flat[$0 + 1])] }
}

private func flat(_ pairs: [[Int]]) -> [UInt32] {
    pairs.flatMap { $0.count == 2 ? $0.map(UInt32.init) : [] }
}

extension ChatState {
    /// The saved state's format; a state saved in another one starts over from the server.
    public static let format = 3

    /// Takes in what an engine call reported changed, and says what that was.
    @discardableResult
    mutating func take(_ report: KitReport) -> Changes {
        var changes = Changes()
        let s = report.scalars
        if epoch != s.epoch { epoch = s.epoch }
        seq = s.seq
        if rootRead != s.rootRead { rootRead = s.rootRead }
        if device != s.device { device = s.device }
        if personalHub != s.personalHub { personalHub = s.personalHub }
        if narration != s.narration { narration = s.narration }
        if narrationAway != s.narrationAway { narrationAway = s.narrationAway }
        if narrationRewrite != s.narrationRewrite { narrationRewrite = s.narrationRewrite }
        if transcription != s.transcription { transcription = s.transcription }
        if transcriptionAway != s.transcriptionAway { transcriptionAway = s.transcriptionAway }
        let voice = s.voiceMaxSeconds.map(Int.init)
        if voiceMaxSeconds != voice { voiceMaxSeconds = voice }
        if admin != s.admin { admin = s.admin }
        if restartHeadless != s.restartHeadless { restartHeadless = s.restartHeadless }
        if restartLogin != s.restartLogin { restartLogin = s.restartLogin }
        if groupChats != s.groupChats { groupChats = s.groupChats }
        if awaitingCopies != Int(s.awaitingCopies) { awaitingCopies = Int(s.awaitingCopies) }
        for topic in report.topics {
            topics[topic.id] = Topic(kit: topic)
            active[topic.id] = topic.active
            changes.topics.insert(topic.id)
        }
        for id in report.removedTopics {
            topics[id] = nil
            changes.topics.insert(id)
        }
        if let groups = report.groups {
            self.groups = Dictionary(groups.map { ($0.id, ProjectGroup(kit: $0)) }, uniquingKeysWith: { $1 })
            changes.groups = true
        }
        if let list = report.list {
            self.list = list
            changes.list = true
        }
        if let pinned = report.pinned {
            let pins = Pins(agents: pinned.agents, projects: pinned.projects)
            if self.pins != pins { self.pins = pins }
            changes.pins = true
        }
        if let queues = report.queues {
            self.queues = Dictionary(queues.map { ($0.topic, MessageQueue(kit: $0)) }, uniquingKeysWith: { $1 })
            changes.queues = true
        }
        if let progress = report.progress {
            self.progress = decoded(progress) ?? [:]
            changes.progress = true
        }
        if let unplaced = report.unplaced {
            let next = unplaced.flatMap { waiting in Pack.messages(waiting.message).map { Unplaced(chat: waiting.chat, message: $0) } }
            if self.unplaced != next { self.unplaced = next }
            changes.unplaced = true
        }
        // A state just loaded has every chat at once.
        let read = together(report.chats) { Pack.messages($0.changed, room: $0.order?.count ?? 0) }
        for (chat, changed) in zip(report.chats, read) {
            changes.chats.insert(chat.key)
            active[chat.key] = chat.active
            if chat.gone {
                messages[chat.key] = nil
                continue
            }
            if let order = chat.order {
                // All of it anew, as in a state just loaded: the list is what was read.
                if changed.count == order.count, zip(changed, order).allSatisfy({ $0.id == $1 }) {
                    messages[chat.key] = changed
                    continue
                }
                let fresh = Dictionary(changed.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
                let held = Dictionary((messages[chat.key] ?? []).map { ($0.id, $0) }, uniquingKeysWith: { $1 })
                messages[chat.key] = order.compactMap { fresh[$0] ?? held[$0] }
                continue
            }
            // Changed in place, then added at the end: the list changes where it stands.
            if messages[chat.key] == nil { messages[chat.key] = [] }
            for (index, position) in chat.updated.enumerated() where Int(position) < messages[chat.key]!.count {
                messages[chat.key]![Int(position)] = changed[index]
            }
            if chat.appended > 0 { messages[chat.key]!.append(contentsOf: changed[chat.updated.count...]) }
        }
        return changes
    }

    /// What the engine's effects ask of the app, from the frame they came with.
    mutating func effects(_ kit: [KitEffect], frame: JSON) -> [Effect] {
        func event(_ index: UInt32?) -> JSON { index.map { frame["events"][Int($0)] } ?? frame }
        var effects: [Effect] = []
        for effect in kit {
            switch effect.kind {
            case "tasks": effects.append(.tasks(TaskList(frame: event(effect.index))))
            case "project_files": projectFiles = ProjectFiles(json: event(effect.index))
            case "paired": effects.append(.paired(device: effect.device ?? "", token: effect.token ?? ""))
            case "connected": effects.append(.connected)
            case "resynced": effects.append(.resynced)
            case "sent": effects.append(.sent(clientId: effect.clientId ?? "", id: effect.id ?? ""))
            case "send_failed":
                effects.append(.sendFailed(clientId: effect.clientId ?? "", message: effect.message ?? ""))
            case "send_again": effects.append(.sendAgain(topic: effect.topic ?? "", afterMs: Int(effect.afterMs ?? 0)))
            case "incoming":
                if let message = find(effect.topic, id: effect.id ?? "") { effects.append(.incoming(message)) }
            case "alerted":
                if let message = find(effect.topic, id: effect.id ?? "") { effects.append(.alerted(message)) }
            case "get_message": effects.append(.getMessage(topic: effect.topic, id: effect.id ?? ""))
            case "older": effects.append(.older(topic: effect.topic, before: effect.id ?? ""))
            case "unshared":
                effects.append(.unshared(topic: effect.topic ?? "", project: effect.project ?? "", by: effect.by ?? ""))
            case "rejected": effects.append(.rejected(code: effect.code ?? "", message: effect.message ?? ""))
            case "toast": effects.append(.toast(effect.text ?? "", warning: effect.warning))
            case "blob":
                if let data = effect.data.flatMap({ Data(base64Encoded: $0) }) {
                    effects.append(.blob(id: effect.id ?? "", mime: effect.mime ?? "", data: data, fileName: effect.fileName))
                }
            case "request_failed": effects.append(.requestFailed(request: effect.request ?? "", message: effect.message ?? ""))
            case "result":
                // The value is the frame's JSON: rare, and read once here.
                let value = effect.value.flatMap { try? JSON.parse($0) } ?? .null
                effects.append(
                    .result(
                        RequestResult(
                            request: effect.request ?? "", ok: effect.ok, value: value, message: effect.message,
                            uncertain: effect.uncertain, refusal: effect.reason.flatMap(WireRefusal.init(rawValue:)),
                            busy: effect.busy)))
            case "narration_part":
                if let data = effect.data.flatMap({ Data(base64Encoded: $0) }) {
                    effects.append(
                        .narrationPart(request: effect.request ?? "", index: Int(effect.part ?? 0), data: data, length: effect.length))
                }
            case "projects": effects.append(.projectsChanged)
            case "push_registered": effects.append(.pushRegistered)
            default: break
            }
        }
        return effects
    }

    enum SavedKeys: String, CodingKey {
        case version, meta, chats
    }

    /// The engine's saved state: everything but the messages, and each chat's messages.
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: SavedKeys.self)
        guard try values.decodeIfPresent(Int.self, forKey: .version) == Self.format else {
            throw DecodingError.dataCorruptedError(
                forKey: .version, in: values, debugDescription: "Saved in another format")
        }
        let meta = try values.decode(String.self, forKey: .meta)
        let chats = try values.decode([String: String].self, forKey: .chats)
        guard let state = ChatState(meta: meta, chats: chats) else {
            throw DecodingError.dataCorruptedError(forKey: .meta, in: values, debugDescription: "Unreadable")
        }
        self = state
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: SavedKeys.self)
        try values.encode(Self.format, forKey: .version)
        try values.encode(savedMeta(), forKey: .meta)
        try values.encode(Dictionary(uniqueKeysWithValues: messages.keys.map { ($0, savedChat($0)) }), forKey: .chats)
    }

    /// Everything but the messages, as the engine saves it.
    /// Current to this copy's own `seq`, though the engine may be past it (`reading`).
    public func savedMeta() -> String { engine.engine.saveMeta(epoch: epoch, seq: seq) }

    /// One chat's messages, as the engine saves them.
    public func savedChat(_ key: String) -> String { engine.engine.saveChat(key: key) }

    /// One of the owner's messages, as the engine saves it; nil once it is gone.
    public func savedSend(_ clientId: String) -> String? { engine.engine.saveSend(clientId: clientId) }

    /// Takes one saved later than the chats, or that it is gone, unless its chat already knows more of it.
    public mutating func takeSend(_ clientId: String, saved: String?) { take(own().loadSend(clientId: clientId, json: saved)) }

    /// A state saved as `savedMeta` and `savedChat` give it; nil when it cannot
    /// be read or was saved in another format. A chat that cannot be read is one with older messages, which
    /// it asks for once it opens.
    public init?(meta: String, chats: [String: String]) {
        self.init()
        guard engine.engine.loadMeta(json: meta) else { return nil }
        let loading = engine.engine
        _ = together(Array(chats)) { loading.loadChat(key: $0.key, json: $0.value) }
        take(engine.engine.everything())
    }
}

extension ChatState {
    /// What a chat's row says under its title while its agent is in `state`,
    /// from its newest message; nil while it holds none.
    public func rowPreview(_ topic: String?, state: AgentState) -> String? {
        engine.engine.rowPreview(topic: topic, state: state.rawValue)
    }

    /// What a chat waits on the owner for while its agent is in `state`: the words beside it and the
    /// buttons on its card both come from this one request, so a button answers only what stands above it.
    public func asking(_ topic: String, state: AgentState) -> Asking? {
        engine.engine.asking(topic: topic, state: state.rawValue)
    }

    /// A shown message's one-line preview, as a quote or a notification
    /// shows it; nil when the chat doesn't hold it.
    public func preview(_ topic: String?, id: String) -> String? {
        engine.engine.preview(topic: topic, id: id)
    }

    /// What a reply's quote shows of a shown message, and who wrote it, as the
    /// chat's rows quote it; nil when the chat doesn't hold it.
    public func quote(_ topic: String?, id: String) -> (text: String, from: String)? {
        engine.engine.quote(topic: topic, id: id).map { ($0.text, $0.from) }
    }

    /// A group's chat as it stands now; nil for another chat.
    public func groupView(_ topic: String, now: Date = Date()) -> GroupView? {
        engine.engine.groupView(topic: topic, nowMs: Int64(now.timeIntervalSince1970 * 1000))
    }

    /// Whether `text`, a reply to the message `reply` or to none, asks no one of the group.
    public func groupAsksNobody(_ topic: String, _ text: String, reply: String?) -> Bool {
        engine.engine.groupAsksNobody(topic: topic, text: text, reply: reply)
    }

    /// Those of `mentions` that a group's `@` offers: a name an agent of the group reads as its own would ask that one.
    public func offered(in topic: String, _ mentions: [Mention]) -> [Mention] {
        let left = Set(engine.engine.groupReadAsMembers(topic: topic, titles: mentions.map(\.name)).map(Int.init))
        return left.isEmpty ? mentions : mentions.enumerated().filter { !left.contains($0.offset) }.map(\.element)
    }

    /// The agents that could join `group`, or a new one, with those `picked` so far; each that can't says why.
    public func groupJoins(_ group: String?, picked: [String], harnesses: [WireHarness]) -> [Joins] {
        engine.engine.groupJoins(group: group, picked: picked, harnesses: encoded(harnesses) ?? "[]")
    }

    /// The people for the group `topic`, of the answer to `group_people`; each that can't be added says why.
    public func groupInvites(_ topic: String, _ people: JSON) -> [Invites] {
        engine.engine.groupInvites(topic: topic, people: encoded(people) ?? "{}")
    }

    /// What adding the person called `name` means; `all` when they get to read all that was said so far.
    public func groupAddingPerson(_ topic: String, name: String, all: Bool) -> String {
        engine.engine.groupAddingPerson(topic: topic, name: name, all: all)
    }

    /// The prose a message the chat shows reads aloud: a running turn's
    /// response without its tool lines while the chat hides them.
    public func spokenText(_ message: Message, toolCalls: Bool = true) -> String {
        engine.engine.spokenText(topic: message.topic, id: message.id, toolCalls: toolCalls)
    }
}

extension Message {
    /// As the engine takes it.
    var kit: KitMessage {
        KitMessage(
            id: id, topic: topic, from: from.rawValue, ts: ts, kind: kind.rawValue, text: text, format: format.rawValue,
            bold: flat(bold),
            buttons: buttons.map { $0.map { KitChoice(text: $0.text, data: $0.data, role: $0.role?.rawValue) } },
            replyPrompt: replyPrompt, replyTo: replyTo, blobs: blobs.map(\.kit), clientId: clientId, edited: edited,
            delivery: delivery?.rawValue, receipt: receipt?.rawValue, cancellable: cancellable == true, error: error, reason: reason, refusal: refusal?.rawValue,
            history: history == true, quiet: quiet == true, routine: routine == true, transcript: transcript, interrupted: interrupted == true, responses: responses,
            thinking: thinking?.map(UInt32.init), progress: progress.flatMap(encoded),
            progressUpdate: progressUpdate.flatMap(encoded), progressItem: progressItem.flatMap(encoded), question: question.flatMap(encoded),
            answered: answered.flatMap(encoded), approval: approval.flatMap(encoded), always: always.flatMap(encoded), denyWords: denyWords == true, secret: secret.flatMap(encoded), links: links, same: same, alert: alert?.rawValue, page: page,
            timer: timer.map { KitTimer(id: $0.id, endsMs: $0.endsMs, state: $0.state.rawValue) }, anchor: anchor,
            refs: refs.flatMap(encoded), origin: origin.flatMap(encoded),
            marks: marks.map { JSON.array($0.map(\.json)).serialized() }, marked: marked.map { $0.map(\.kit) },
            spoken: spoken.map { JSON.array($0.map(\.wire)).serialized() }, pageMarks: pageMarks.flatMap(encoded),
            mentions: mentions.flatMap(encoded), note: note.flatMap(encoded),
            rev: rev ?? 0)
    }
}

extension Blob {
    init(kit b: KitBlob) {
        self.init(
            id: b.id, mime: b.mime, size: Int(b.size), width: b.width.map(Int.init), height: b.height.map(Int.init),
            fileName: b.fileName, duration: b.duration.map(Int.init), durationMs: b.durationMs.map(Int.init),
            subtitles: b.subtitles.isEmpty
                ? nil
                : b.subtitles.map {
                    Subtitle(
                        id: $0.id, fileName: $0.fileName, role: Subtitle.Role(rawValue: $0.role) ?? .subtitles, label: $0.label,
                        language: $0.language, cues: Int($0.cues))
                })
    }

    var kit: KitBlob {
        KitBlob(
            id: id, mime: mime, size: UInt32(max(0, size)), width: width.map(UInt32.init), height: height.map(UInt32.init),
            fileName: fileName, duration: duration.map(UInt32.init), durationMs: durationMs.map(UInt32.init), frameRate: nil,
            subtitles: (subtitles ?? []).map {
                KitTrack(id: $0.id, fileName: $0.fileName, role: $0.role.rawValue, label: $0.label, language: $0.language, cues: UInt32($0.cues))
            })
    }
}

extension Spoken {
    /// As the wire has it.
    var wire: JSON {
        var object: [String: JSON] = [:]
        if let mark { object["mark"] = .number(Double(mark)) }
        if let blob { object["blob"] = blob.wire }
        if let transcript { object["transcript"] = .string(transcript) }
        return .object(object)
    }
}

extension Topic {
    init(kit t: KitTopic) {
        self.init(
            id: t.id, title: t.title, state: AgentState(rawValue: t.state) ?? .unknown, group: t.group, master: t.master,
            manager: t.manager, managers: t.managers, read: t.read, createdMs: t.createdMs,
            picture: t.emoji.map(ChatPicture.emoji) ?? t.image.map { t.generated ? .generated($0) : .image($0) },
            tools: t.tools.map { ToolCall(name: $0.name, detail: $0.detail, done: $0.done) },
            subagents: (decoded(t.subagents) as [WireSubagent]?)?.map(Subagent.init(wire:)) ?? [],
            pins: t.pins.map { PagePin(page: $0.page, title: $0.title, blob: $0.blob) }, muted: t.muted, kept: t.kept, ephemeral: t.ephemeral,
            reloadPending: t.reloadPending, staleMs: t.staleMs, stoppingMs: t.stoppingMs, staleBuild: decoded(t.staleBuild), teamMember: decoded(t.teamMember), deletion: t.deletion, lacks: t.lacks.flatMap(WireTopicLacks.init(rawValue:)), ended: t.ended, limitResetsMs: t.limitResetsMs,
            background: t.backgroundJobs.map { WireTopicBackground(jobs: $0, since_ms: t.backgroundSinceMs ?? 0) }, runningJobs: Int(t.runningJobs), turnStartedMs: t.turnStartedMs, permissionMode: t.permissionMode, headless: t.headless, choiceMs: t.choiceMs, compactingMs: t.compactingMs, deletesMs: t.deletesMs, sandbox: decoded(t.sandbox), worker: decoded(t.worker), checkout: decoded(t.checkout), declared: decoded(t.declared),
            shared: decoded(t.shared), shares: decoded(t.shares) ?? [], start: decoded(t.start),
            conversation: t.conversation, fleetKey: t.fleetKey, provider: t.provider,
            snoozedUntilMs: t.snoozedUntilMs, settled: decoded(t.settled), git: decoded(t.git))
        counted = AgentState(rawValue: t.counted) ?? .unknown
        groupChat = decoded(t.groupChat)
        log = t.log.map { LogName(worker: $0.worker, chat: $0.chat) }
        menu = t.menu
    }
}

extension ProjectGroup {
    init(kit g: KitProjectGroup) {
        self.init(
            id: g.id, name: g.name, sharedBy: g.sharedBy, sharedState: g.sharedState.flatMap(WirePeerState.init(rawValue:)),
            sandbox: decoded(g.sandbox), projectId: g.projectId)
    }
}

extension MessageQueue {
    init(kit q: KitQueue) {
        self.init(topic: q.topic, items: q.items.map { Item(id: $0.id, text: $0.text) }, sending: q.sending, paused: q.paused)
    }
}

extension ChatState {
    /// A copy to read away from the app's own, such as while saving: it reads
    /// the same engine without counting as a copy that changes, so the app's
    /// own state changes in place. Never change it.
    public var reading: ChatState {
        var copy = self
        copy.engine = EngineBox(engine.engine)
        return copy
    }
}

/// Reads the messages the engine packs (`ffi_chat::Pack`): each field in
/// order, little-endian, strings as a length and UTF-8, optionals after a
/// 0 or 1 byte, lists after their count.
struct Pack {
    /// `room`: how many there are at most, where known, so a long list is not moved as it grows.
    static func messages(_ data: Data, room: Int = 0) -> [Message] {
        data.withUnsafeBytes { messages($0, room: room) }
    }

    static func messages(_ bytes: UnsafeRawBufferPointer, room: Int = 0) -> [Message] {
        var pack = Pack(bytes: bytes)
        var messages: [Message] = []
        // Each takes 100 bytes or more: a few changed ones don't get the room of the whole chat.
        messages.reserveCapacity(min(room, bytes.count / 100))
        while pack.offset < bytes.count { messages.append(pack.message()) }
        return messages
    }

    let bytes: UnsafeRawBufferPointer
    var offset = 0

    init(bytes: UnsafeRawBufferPointer) {
        self.bytes = bytes
    }

    mutating func u8() -> UInt8 {
        defer { offset += 1 }
        return bytes[offset]
    }

    mutating func u32() -> UInt32 {
        defer { offset += 4 }
        return UInt32(littleEndian: bytes.loadUnaligned(fromByteOffset: offset, as: UInt32.self))
    }

    mutating func u64() -> UInt64 {
        defer { offset += 8 }
        return UInt64(littleEndian: bytes.loadUnaligned(fromByteOffset: offset, as: UInt64.self))
    }

    mutating func i64() -> Int64 { Int64(bitPattern: u64()) }
    mutating func f64() -> Double { Double(bitPattern: u64()) }
    mutating func bool() -> Bool { u8() != 0 }

    mutating func str() -> String {
        let count = Int(u32())
        defer { offset += count }
        return String(decoding: UnsafeRawBufferPointer(rebasing: bytes[offset..<offset + count]), as: UTF8.self)
    }

    mutating func opt<T>(_ read: (inout Pack) -> T) -> T? {
        u8() == 0 ? nil : read(&self)
    }

    mutating func list<T>(_ read: (inout Pack) -> T) -> [T] {
        let count = Int(u32())
        var items: [T] = []
        items.reserveCapacity(count)
        for _ in 0..<count { items.append(read(&self)) }
        return items
    }

    // Without `opt`'s closure: nearly every field read is one of these.
    mutating func ostr() -> String? { u8() == 0 ? nil : str() }
    mutating func ou32() -> Int? { u8() == 0 ? nil : Int(u32()) }

    /// A list of strings, or none.
    mutating func ostrs() -> [String]? {
        guard u8() != 0 else { return nil }
        let count = Int(u32())
        var items: [String] = []
        items.reserveCapacity(count)
        for _ in 0..<count { items.append(str()) }
        return items
    }

    mutating func blob() -> Blob {
        let id = str(), mime = str(), size = Int(u32())
        let (width, height, fileName) = (ou32(), ou32(), ostr())
        let (duration, durationMs) = (ou32(), ou32())
        _ = opt { $0.f64() }
        let tracks = list { p in
            Subtitle(
                id: p.str(), fileName: p.str(), role: Subtitle.Role(rawValue: p.str()) ?? .subtitles, label: p.str(),
                language: p.ostr(), cues: Int(p.u32()))
        }
        return Blob(
            id: id, mime: mime, size: size, width: width, height: height, fileName: fileName, duration: duration,
            durationMs: durationMs, subtitles: tracks.isEmpty ? nil : tracks)
    }

    mutating func message() -> Message {
        let id = str(), topic = ostr()
        let from: Sender = bool() ? .owner : .agent
        let ts = i64()
        let kind = MessageKind(rawValue: str()) ?? .text
        let text = str()
        let format = MessageFormat(rawValue: str()) ?? .plain
        let bold = pairs(list { $0.u32() })
        let buttons = list { p in
            p.list { p in Choice(text: p.str(), data: p.str(), role: p.ostr().flatMap(WireButtonRole.init(rawValue:))) }
        }
        let replyPrompt = bool(), replyTo = ostr()
        let blobs = list { $0.blob() }
        let clientId = ostr()
        let edited = opt { $0.i64() }
        let delivery = ostr().flatMap(Delivery.init(rawValue:))
        var message = Message(
            id: id, topic: topic, from: from, ts: ts, kind: kind, text: text, format: format, bold: bold,
            buttons: buttons, replyPrompt: replyPrompt, replyTo: replyTo, blobs: blobs, clientId: clientId, edited: edited,
            delivery: delivery)
        message.receipt = ostr().flatMap(WireReceipt.init(rawValue:))
        message.cancellable = bool() ? true : nil
        message.error = ostr()
        message.reason = ostr()
        message.refusal = ostr().flatMap(WireRefusal.init(rawValue:))
        message.history = bool() ? true : nil
        message.quiet = bool() ? true : nil
        message.routine = bool() ? true : nil
        message.transcript = ostr()
        message.interrupted = bool() ? true : nil
        message.responses = ostrs()
        message.thinking = opt { p in p.list { Int($0.u32()) } }
        message.progress = decoded(ostr())
        message.progressUpdate = decoded(ostr())
        message.progressItem = decoded(ostr())
        message.question = decoded(ostr())
        message.answered = decoded(ostr())
        message.approval = decoded(ostr())
        message.always = decoded(ostr())
        message.denyWords = bool() ? true : nil
        message.secret = decoded(ostr())
        message.links = ostrs()
        message.same = ostrs()
        message.alert = ostr().flatMap(AlertSound.init(rawValue:))
        message.page = ostr()
        message.timer = opt { p in
            AgentTimer(id: p.str(), endsMs: p.i64(), state: AgentTimer.State(rawValue: p.str()) ?? .running)
        }
        message.anchor = ostr()
        message.refs = decoded(ostr())
        message.origin = decoded(ostr())
        message.marks = decoded(ostr(), as: [WireMark].self).map { $0.map(Mark.init(wire:)) }
        message.marked = opt { p in p.list { $0.blob() } }
        message.planMarks()
        message.spoken = decoded(ostr(), as: [WireSpoken].self).map { $0.map(Spoken.init(wire:)) }
        message.pageMarks = decoded(ostr(), as: [WirePageMarkShown].self).flatMap { $0.isEmpty ? nil : $0 }
        message.mentions = decoded(ostr())
        message.note = decoded(ostr())
        message.inGroup = decoded(ostr())
        message.edits = decoded(ostr(), as: [WireLiveEdit].self).flatMap { $0.isEmpty ? nil : $0 }
        message.editsLink = ostr()
        message.parts = decoded(ostr(), as: [WirePart].self).flatMap { $0.isEmpty ? nil : $0 }
        let rev = u64()
        message.rev = rev == 0 ? nil : rev
        message.isOwn = bool()
        message.offersSendAgain = bool()
        message.resendText = ostr()
        message.isStatus = bool()
        message.mayBeSpoken = bool()
        message.isThinking = bool() ? true : nil
        message.step = bool() ? true : nil
        message.isBlank = bool()
        message.row = ostr()
        message.unlogged = bool()
        message.writing = bool()
        message.writingSettled = u32()
        message.writingDone = bool()
        return message
    }
}
