import Foundation

/// Side effects of applying a server frame, for the UI layer to act on.
public enum Effect: Equatable, Sendable {
    case paired(device: String, token: String)
    case rejected(code: String, message: String)
    case toast(String)
    case sendFailed(clientId: String, message: String)
    case sent(clientId: String, id: String)
    case incoming(Message)
    /// A live `message` or `edit` first brought an agent's alert, such as a
    /// timer ringing; `Message.liveAlert(at:)` says whether it still sounds.
    case alerted(Message)
    case blob(id: String, mime: String, data: Data, fileName: String?)
    case tasks(TaskList)
    case requestFailed(request: String, message: String)
    case result(RequestResult)
    /// One piece of a narration, in order, with the whole reading's estimated
    /// length in seconds; its `narration_result` follows the last.
    case narrationPart(request: String, index: Int, data: Data, length: Double?)
    case pushRegistered
    /// A connection came online, with a `welcome` or a `snapshot`: lists
    /// pushed only as they change, such as project files, are asked for again.
    case connected
    /// A `snapshot` replaced the state held.
    case resynced
    /// A `progress` event did not apply to the copy held: ask for the
    /// message's current copy, once, as `get_message`.
    case getMessage(topic: String?, id: String)
    /// A chat another person shared is gone here: the share ended, its role
    /// no longer covers it, or its sharer deleted it.
    case unshared(topic: String, project: String, by: String)
    /// The Claude login's status changed; ask for it again.
    case claudeLoginChanged
    /// A project machine changed state: the container projects shown are read again.
    case machinesChanged
    /// The people on this computer, the shares, or the jobs, each pushed whole:
    /// kept by the app apart from the chats, so they redraw only what shows them.
    case people(People)
    case shares(WireShares)
    case jobs(Jobs)
    /// This person's providers, pushed whole after each change.
    case providers(Providers)
}

/// The reply to a schedule or task request.
public struct RequestResult: Equatable, Sendable {
    public var request: String
    public var ok: Bool
    public var value: JSON = .null
    public var message: String?
    /// The request reached Muxscope but nobody knows whether it took effect.
    public var uncertain = false
    /// Why the worker refused it for a project machine; `message` says so for
    /// people. Nothing reached the machine, so it is never uncertain.
    public var refusal: WireRefusal?
    /// Refused because too many requests already wait: it ran nothing, and a
    /// read may be asked again ([`RequestRetry`]).
    public var busy = false

    public init(
        request: String, ok: Bool, value: JSON = .null, message: String? = nil, uncertain: Bool = false,
        refusal: WireRefusal? = nil, busy: Bool = false
    ) {
        self.busy = !ok && busy
        self.request = request
        self.ok = ok
        self.value = value
        self.message = message
        self.refusal = ok ? nil : refusal
        self.uncertain = uncertain && self.refusal == nil
    }
}

/// A chat in the list, with the members of its team beneath it when it
/// manages one, each member that manages with its own team beneath it.
public struct TreeRow: Equatable, Sendable, Identifiable {
    public var topic: Topic
    /// Its direct members, in the list's order, wherever they run.
    public var team: [TreeRow]
    public var id: String { topic.id }

    /// Everyone beneath it at any depth, each manager followed by its own.
    public var members: [Topic] { team.flatMap { [$0.topic] + $0.members } }

    public init(topic: Topic, team: [TreeRow] = []) {
        self.topic = topic
        self.team = team
    }

    /// A team one level deep.
    public init(topic: Topic, members: [Topic]) {
        self.init(topic: topic, team: members.map { TreeRow(topic: $0) })
    }
}

public struct TreeSection: Equatable, Sendable, Identifiable {
    public var id: String
    public var title: String
    public var rows: [TreeRow]
    /// A container project listed with no agents yet: how its machine is.
    public var status: ProjectStatus?

    public init(id: String, title: String, rows: [TreeRow], status: ProjectStatus? = nil) {
        self.id = id
        self.title = title
        self.rows = rows
        self.status = status
    }

    /// A section where no chat manages another.
    public init(id: String, title: String, topics: [Topic]) {
        self.init(id: id, title: title, rows: topics.map { TreeRow(topic: $0) })
    }

    /// Every chat it shows, each manager followed by its members.
    public var topics: [Topic] { rows.flatMap { [$0.topic] + $0.members } }
}

public struct Tree: Equatable, Sendable {
    public var master: Topic?
    public var sections: [TreeSection]
}

public struct SearchHit: Equatable, Sendable, Identifiable {
    public var topic: String?
    public var message: Message
    public var id: String { message.id }

    /// The message as one plain line, as the chat list previews it: without
    /// bold, code, or heading marks, and from just before the match when it
    /// comes later, so the match shows.
    public func snippet(_ query: String) -> String {
        let plain = Message.linkLabels(message.text)
            .replacingOccurrences(of: "**", with: "")
            .replacingOccurrences(of: "`", with: "")
            .split(whereSeparator: \.isNewline)
            .map { $0.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces) }
            .joined(separator: " ")
            .split(whereSeparator: \.isWhitespace)
            .joined(separator: " ")
        let needle = query.trimmingCharacters(in: .whitespaces)
        guard !needle.isEmpty,
            let range = plain.range(of: needle, options: [.caseInsensitive, .diacriticInsensitive])
        else { return String(plain.prefix(140)) }
        let at = plain.distance(from: plain.startIndex, to: range.lowerBound)
        if at < 40 { return String(plain.prefix(140)) }
        let start = plain.index(range.lowerBound, offsetBy: -30)
        return "…" + plain[start...].prefix(140)
    }
}

/// The app's synchronized view of the server, merged into local history.
public struct ChatState: Codable, Equatable, Sendable {
    public static let rootKey = ""
    public static let maxMessages = 1500

    public var epoch = ""
    public var seq: UInt64 = 0
    public var groups: [String: ProjectGroup] = [:]
    public var topics: [String: Topic] = [:]
    public var messages: [String: [Message]] = [:]
    public var rootRead: UInt64 = 0
    public var personalHub = false
    /// The server reads replies aloud with a voice service.
    public var narration = false
    /// The server rewrites replies for listening, so it wants them whole.
    public var narrationRewrite = false
    /// Muxscope can transcribe voice, which spoken mark notes need.
    public var transcription = false
    /// The most voice one send carries, in seconds, as the server last said;
    /// nil until it has.
    public var voiceMaxSeconds: Int?
    public var device: String?
    /// Messages queued per agent chat for after the agent's turn, as the server holds them.
    public var queues: [String: MessageQueue] = [:]
    /// Queued messages a server restart dropped before they were sent, kept so
    /// the owner can choose to queue them again.
    public var droppedQueues: [String: [MessageQueue.Item]] = [:]
    /// Every project file, as the server last listed or pushed them; asked
    /// for again on each connection, so never saved.
    public var projectFiles = ProjectFiles()
    /// This device's person is the admin, whose devices manage people.
    public var admin = false
    /// The providers layer's version; 0 when the server has none, and the
    /// provider screens hide.
    public var providersVersion = 0

    /// Messages whose copy was asked for with `get_message`, by `awaitingKey`,
    /// with the `progress` events held back meanwhile. Only for this connection.
    var awaiting: [String: Awaiting] = [:]
    /// How many messages' copies are still on their way.
    public var awaitingCopies: Int { awaiting.count }

    /// The saved state's format; a state saved in another one starts over from the server.
    public static let format = 2
    var version = ChatState.format

    public init() {}

    enum CodingKeys: String, CodingKey {
        case version, epoch, seq, groups, topics, messages, rootRead, personalHub, narration, narrationRewrite, transcription
        case voiceMaxSeconds
        case device, queues, droppedQueues
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        guard try values.decodeIfPresent(Int.self, forKey: .version) == Self.format else {
            throw DecodingError.dataCorruptedError(
                forKey: .version, in: values, debugDescription: "Saved in another format")
        }
        epoch = try values.decode(String.self, forKey: .epoch)
        seq = try values.decode(UInt64.self, forKey: .seq)
        groups = try values.decode([String: ProjectGroup].self, forKey: .groups)
        topics = try values.decode([String: Topic].self, forKey: .topics)
        messages = try values.decode([String: [Message]].self, forKey: .messages)
        rootRead = try values.decode(UInt64.self, forKey: .rootRead)
        personalHub = try values.decode(Bool.self, forKey: .personalHub)
        narration = try values.decode(Bool.self, forKey: .narration)
        narrationRewrite = try values.decode(Bool.self, forKey: .narrationRewrite)
        transcription = try values.decodeIfPresent(Bool.self, forKey: .transcription) ?? false
        voiceMaxSeconds = try values.decodeIfPresent(Int.self, forKey: .voiceMaxSeconds)
        device = try values.decodeIfPresent(String.self, forKey: .device)
        queues = try values.decode([String: MessageQueue].self, forKey: .queues)
        droppedQueues = try values.decode([String: [MessageQueue.Item]].self, forKey: .droppedQueues)
    }

    public static func key(_ topic: String?) -> String { topic ?? rootKey }

    /// Content keys of the messages held, newest first: a snapshot leaves out
    /// transcript history the app already has.
    public func knownKeys(limit: Int = 8000) -> [String] {
        // Only each keyed message's time and keys are sorted, not whole messages.
        var held: [(ts: Int64, same: [String])] = []
        for list in messages.values {
            for message in list {
                if let same = message.same, !same.isEmpty { held.append((message.ts, same)) }
            }
        }
        held.sort { $0.ts > $1.ts }
        var keys: [String] = []
        for entry in held {
            keys += entry.same
            if keys.count >= limit { break }
        }
        return Array(keys.prefix(limit))
    }

    // MARK: Server frames

    public mutating func apply(_ frame: JSON) -> [Effect] {
        switch frame["type"].string {
        case "paired":
            guard let device = frame["device"].string, let token = frame["token"].string else {
                return []
            }
            self.device = device
            return [.paired(device: device, token: token)]
        case "snapshot":
            // A new connection: copies asked for on the last one never come.
            awaiting = [:]
            applySnapshot(frame)
            return [.connected, .resynced]
        case "message_copy":
            applyMessageCopy(frame)
            return []
        case "welcome":
            awaiting = [:]
            guard let welcome = try? frame.decode(WireWelcome.self) else { return [.connected] }
            epoch = welcome.epoch
            device = welcome.device
            apply(welcome.features)
            return [.connected]
        case "error":
            let code = frame["code"].string ?? "error"
            let message = frame["message"].string ?? "Request failed"
            if code == "request" || code == "busy", let id = frame["id"].string {
                // Refused before it ran: certainly not applied.
                return [.result(RequestResult(request: id, ok: false, message: message, busy: code == "busy"))]
            }
            if code == "request" {
                return [.requestFailed(request: frame["request"].string ?? "", message: message)]
            }
            return [.rejected(code: code, message: message)]
        case "sent":
            guard let client = frame["client_id"].string, let id = frame["id"].id else { return [] }
            confirmSent(clientId: client, id: id)
            return [.sent(clientId: client, id: id)]
        case "send_failed":
            guard let client = frame["client_id"].string else { return [] }
            let message = frame["message"].string ?? "Not sent"
            let refusal = WireRefusal(frame: frame)
            updateLocal(clientId: client) {
                $0.delivery = .failed
                $0.error = message
                $0.refusal = refusal
            }
            return [.sendFailed(clientId: client, message: message)]
        case "toast":
            return frame["text"].string.map { [.toast($0)] } ?? []
        case "blob":
            guard let id = frame["blob"].string, let encoded = frame["data"].string,
                let data = Data(base64Encoded: encoded)
            else { return [] }
            return [
                .blob(
                    id: id, mime: frame["mime"].string ?? "application/octet-stream", data: data,
                    fileName: frame["file_name"].string)
            ]
        case "tasks":
            // Pushed lists are events; a replayed one is already applied.
            if let seq = frame["seq"].number.map({ UInt64($0) }) {
                if seq <= self.seq { return [] }
                self.seq = seq
            }
            return [.tasks(TaskList(frame: frame))]
        case "narration_part":
            guard let request = frame["request"].string, let index = frame["index"].number,
                let data = frame["data"].string.flatMap({ Data(base64Encoded: $0) })
            else { return [] }
            return [.narrationPart(request: request, index: Int(index), data: data, length: frame["length"].number)]
        case "narration_result":
            guard let request = frame["request"].string else { return [] }
            let ok = frame["ok"].bool == true
            return [.result(RequestResult(request: request, ok: ok, value: frame, message: ok ? nil : frame["message"].string))]
        case "queue_result":
            guard let request = frame["request"].string else { return [] }
            return [.result(RequestResult(request: request, ok: true, value: frame))]
        case "timer_result":
            // The timer's `edit` follows.
            guard let request = frame["request"].string else { return [] }
            let ok = frame["ok"].bool == true
            return [
                .result(
                    RequestResult(
                        request: request, ok: ok, message: ok ? nil : frame["message"].string ?? "Request failed",
                        refusal: WireRefusal(frame: frame)))
            ]
        case "page_result":
            // A page's saved state, or a pin; `data` is absent when nothing was saved.
            guard let request = frame["request"].string else { return [] }
            let ok = frame["ok"].bool == true
            return [
                .result(
                    RequestResult(
                        request: request, ok: ok, value: frame["data"],
                        message: ok ? nil : frame["message"].string ?? "Request failed",
                        refusal: WireRefusal(frame: frame)))
            ]
        case "schedule_result", "task_result", "agents_result", "people_result", "projects_result", "shares_result",
            "jobs_result", "claude_login_result", "providers_result":
            guard let request = frame["request"].string else { return [] }
            let ok = frame["ok"].bool == true
            return [
                .result(
                    RequestResult(
                        request: request, ok: ok, value: frame["value"],
                        message: ok ? nil : frame["message"].string ?? "Request failed",
                        uncertain: frame["uncertain"].bool == true, refusal: WireRefusal(frame: frame)))
            ]
        case "features":
            // What the server can do changed while connected, such as a
            // person's voice coming from the admin.
            if let seq = frame["seq"].number.map({ UInt64($0) }) {
                if seq <= self.seq { return [] }
                self.seq = seq
            }
            if let features = try? frame["features"].decode(WireFeatures.self) { apply(features) }
            return []
        case "jobs", "shares", "people", "claude_login", "machines", "providers":
            // Pushed whole, so a replayed one only repeats what is held.
            if let seq = frame["seq"].number.map({ UInt64($0) }) {
                if seq <= self.seq { return [] }
                self.seq = seq
            }
            return applySharing(frame)
        case "push_registered":
            return [.pushRegistered]
        case "pong":
            return []
        case "events":
            // Several events at once, such as the missed ones after a reconnect.
            var effects: [Effect] = []
            for event in frame["events"].array ?? [] { effects += apply(event) }
            if let seq = frame["seq"].number.map({ UInt64($0) }) { self.seq = max(self.seq, seq) }
            return effects
        default:
            guard let seq = frame["seq"].number.map({ UInt64($0) }) else { return [] }
            if seq <= self.seq { return [] }
            self.seq = seq
            return applyEvent(frame)
        }
    }

    mutating func apply(_ features: WireFeatures) {
        personalHub = features.personal_hub
        narration = features.narration
        narrationRewrite = features.narration_rewrite
        transcription = features.transcription ?? false
        if features.voice_max_seconds > 0 { voiceMaxSeconds = Int(features.voice_max_seconds) }
        admin = features.admin ?? false
        providersVersion = Int(features.providers ?? 0)
    }

    /// Decodes each element on its own, so one the app cannot read leaves the rest.
    static func each<T: Decodable>(_ json: JSON, _ type: T.Type) -> [T] {
        (json.array ?? []).compactMap { try? $0.decode(type) }
    }

    mutating func applySnapshot(_ frame: JSON) {
        guard let epoch = frame["epoch"].string, let seq = frame["seq"].number else { return }
        let restarted = epoch != self.epoch
        var queues: [String: MessageQueue] = [:]
        for queue in Self.each(frame["queues"], WireQueue.self) { queues[queue.topic] = MessageQueue(wire: queue) }
        if restarted {
            // Items the old server still held were never sent: it would have removed them.
            for (topic, old) in self.queues where !old.items.isEmpty && queues[topic] == nil {
                droppedQueues[topic, default: []] += old.items
            }
        }
        self.queues = queues
        self.epoch = epoch
        self.seq = UInt64(seq)
        device = frame["device"].string ?? device
        if let features = try? frame["features"].decode(WireFeatures.self) { apply(features) }
        groups = Dictionary(
            Self.each(frame["groups"], WireGroup.self).map { ($0.id, ProjectGroup(wire: $0)) }, uniquingKeysWith: { $1 })
        var topics: [String: Topic] = [:]
        for wire in Self.each(frame["topics"], WireTopic.self) {
            var topic = Topic(wire: wire)
            topic.read = max(topic.read, self.topics[topic.id]?.read ?? 0)
            topics[topic.id] = topic
        }
        // Topics missing from a snapshot were deleted on the server.
        for key in messages.keys where key != Self.rootKey && topics[key] == nil {
            messages[key] = nil
        }
        self.topics = topics
        rootRead = max(rootRead, UInt64(frame["root_read"].string ?? "") ?? 0)
        // Read whole, revisions included.
        upsert(contentsOf: (frame["messages"].array ?? []).compactMap(Message.init(json:)))
    }

    mutating func applyEvent(_ frame: JSON) -> [Effect] {
        switch frame["type"].string {
        case "queue":
            if let wire = try? frame.decode(WireQueue.self) {
                let queue = MessageQueue(wire: wire)
                queues[queue.topic] = queue.items.isEmpty && queue.sending == nil && !queue.paused ? nil : queue
            }
        case "group":
            if let group = try? frame["group"].decode(WireGroup.self) {
                groups[group.id] = ProjectGroup(wire: group)
            }
        case "topic":
            if let wire = try? frame["topic"].decode(WireTopic.self) {
                var topic = Topic(wire: wire)
                topic.read = max(topic.read, topics[topic.id]?.read ?? 0)
                topics[topic.id] = topic
            }
        case "project_files":
            projectFiles = ProjectFiles(json: frame)
        case "topic_deleted":
            if let id = frame["topic"].string {
                let gone = topics.removeValue(forKey: id)
                messages[id] = nil
                if let gone, let shared = gone.shared {
                    let project = gone.group.flatMap { groups[$0]?.name } ?? gone.title
                    return [.unshared(topic: id, project: project, by: shared.by)]
                }
            }
        case "message":
            guard let message = Message(json: frame["message"]) else { return [] }
            let previous = find(message.topic, id: message.id)
            upsert(message)
            var effects: [Effect] = []
            if message.from == .agent && previous == nil && !message.isBlank && !message.isHistory {
                effects.append(.incoming(message))
            }
            if Self.bringsAlert(message, over: previous) { effects.append(.alerted(message)) }
            return effects
        case "messages":
            // A revived conversation's transcript, all at once; never incoming.
            upsert(contentsOf: (frame["messages"].array ?? []).compactMap(Message.init(json:)))
        case "progress":
            return applyProgress(frame)
        case "edit":
            guard let message = Message(json: frame["message"]) else { return [] }
            let previous = find(message.topic, id: message.id)
            upsert(message)
            if Self.bringsAlert(message, over: previous) { return [.alerted(message)] }
        case "buttons_cleared":
            // A question menu that loses its buttons takes no more answers.
            if let id = frame["id"].id {
                update(frame["topic"].string, id: id) { $0.resolveQuestion() }
            }
        case "outcome":
            if let id = frame["id"].id, let outcome = Outcome(rawValue: frame["outcome"].string ?? "") {
                // A refusal comes twice: first alone, then with why. As the
                // server keeps it, each outcome replaces the reason.
                let reason = outcome == .rejected ? frame["reason"].string.flatMap { $0.isEmpty ? nil : $0 } : nil
                update(frame["topic"].string, id: id) {
                    $0.delivery = outcome == .accepted ? .accepted : .rejected
                    $0.reason = reason
                }
            }
        case "delivered":
            if let id = frame["id"].id {
                for key in Array(messages.keys) {
                    guard let index = messages[key]?.firstIndex(where: { $0.id == id }) else {
                        continue
                    }
                    if messages[key]![index].delivery == .queued || messages[key]![index].delivery == .sending {
                        messages[key]![index].delivery = .delivered
                    }
                }
            }
        case "read":
            if let upto = frame["upto"].id.flatMap(UInt64.init) {
                markRead(frame["topic"].string, upto: upto)
            }
        default:
            break
        }
        return []
    }

    /// The sharing events: pushed whole, each replacing what was held.
    mutating func applySharing(_ frame: JSON) -> [Effect] {
        switch frame["type"].string {
        case "jobs": [.jobs(Jobs(json: frame))]
        case "shares": [.shares(WireShares(json: frame))]
        case "people": [.people(People(json: frame))]
        case "claude_login": [.claudeLoginChanged]
        case "machines": [.machinesChanged]
        case "providers": [.providers(Providers(json: frame))]
        default: []
        }
    }

    // MARK: Messages

    /// A live agent message with an alert its earlier copy lacked, as a
    /// timer's edit when it rings.
    static func bringsAlert(_ message: Message, over previous: Message?) -> Bool {
        message.from == .agent && message.alert != nil && !message.isHistory && previous?.alert == nil
    }

    public func find(_ topic: String?, id: String) -> Message? {
        messages[Self.key(topic)]?.first { $0.id == id }
    }

    mutating func update(_ topic: String?, id: String, _ change: (inout Message) -> Void) {
        let key = Self.key(topic)
        guard let index = messages[key]?.firstIndex(where: { $0.id == id }) else { return }
        change(&messages[key]![index])
    }

    mutating func updateLocal(clientId: String, _ change: (inout Message) -> Void) {
        for key in Array(messages.keys) {
            if let index = messages[key]?.firstIndex(where: { $0.clientId == clientId && $0.from == .owner }) {
                change(&messages[key]![index])
                return
            }
        }
    }

    /// The server's content keys say when transcript history repeats a live message.
    static func sameContent(_ a: Message, _ b: Message) -> Bool {
        let other = b.same ?? []
        return (a.same ?? []).contains(where: other.contains)
    }

    static func sortKey(_ message: Message) -> UInt64 {
        message.numericId > 0 ? message.numericId : UInt64(max(message.ts, 0)) * 1000 + 999
    }

    /// Insert or replace by ID; owner echoes replace their local placeholder.
    public mutating func upsert(_ incoming: Message) {
        upsert(contentsOf: [incoming])
    }

    /// Insert or replace each message in order, as `upsert` does one. Each
    /// chat's list is changed in place and sorted at most once, so a batch,
    /// such as a snapshot or a conversation's history, costs about as much as
    /// one message.
    public mutating func upsert<Messages: Sequence>(contentsOf incoming: Messages) where Messages.Element == Message {
        var batches: [String: [Message]] = [:]
        var order: [String] = []
        for message in incoming {
            let key = Self.key(message.topic)
            if batches[key] == nil { order.append(key) }
            batches[key, default: []].append(message)
        }
        for key in order {
            // Taken out of the dictionary, the list is changed in place.
            var list = messages.removeValue(forKey: key) ?? []
            let batch = batches[key] ?? []
            // A large batch looks up IDs and live content by hash, built once; a
            // removal shifts positions, so the next lookup rebuilds them. A few
            // messages, as most frames carry, scan instead.
            let hashed = batch.count >= 16
            var positions: [String: Int]?
            var live: Set<String>?
            var sorted = true
            func position(_ id: String) -> Int? {
                guard hashed else { return list.firstIndex { $0.id == id } }
                if positions == nil {
                    positions = Dictionary(list.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { $1 })
                }
                return positions?[id]
            }
            func repeatsLive(_ message: Message) -> Bool {
                guard hashed else { return list.contains { !$0.isHistory && Self.sameContent($0, message) } }
                if live == nil { live = Set(list.lazy.filter { !$0.isHistory }.flatMap { $0.same ?? [] }) }
                return (message.same ?? []).contains { live?.contains($0) == true }
            }
            for incoming in batch {
                var message = incoming
                // Nothing to show; an edit that empties a message removes it.
                if message.isBlank {
                    if let index = position(message.id) {
                        list.remove(at: index)
                        positions = nil
                    }
                    continue
                }
                // Transcript history and live delivery can carry the same message.
                if message.isHistory {
                    if repeatsLive(message) {
                        // A corrected copy of a history message that matches a live one
                        // also retires the earlier copy.
                        if let index = position(message.id), list[index].isHistory {
                            list.remove(at: index)
                            positions = nil
                        }
                        continue
                    }
                } else if let same = message.same, !same.isEmpty {
                    let before = list.count
                    list.removeAll { $0.isHistory && Self.sameContent($0, message) }
                    if list.count != before { positions = nil }
                    live?.formUnion(same)
                }
                if let index = position(message.id) {
                    let previous = list[index]
                    if message.from == .owner {
                        message.delivery = Self.delivery(previous, message)
                        message.reason = Self.reason(previous, message)
                    }
                    if Self.sortKey(previous) != Self.sortKey(message) { sorted = false }
                    list[index] = message
                    continue
                }
                if message.from == .owner, let client = message.clientId,
                    let index = list.firstIndex(where: { $0.clientId == client && $0.from == .owner })
                {
                    message.delivery = Self.delivery(list[index], message)
                    message.reason = Self.reason(list[index], message)
                    list.remove(at: index)
                    positions = nil
                }
                if let last = list.last, Self.sortKey(last) > Self.sortKey(message) { sorted = false }
                positions?[message.id] = list.count
                list.append(message)
            }
            if !sorted { list.sort { Self.sortKey($0) < Self.sortKey($1) } }
            if list.count > Self.maxMessages { list.removeFirst(list.count - Self.maxMessages) }
            messages[key] = list.isEmpty ? nil : list
        }
    }

    static func rank(_ delivery: Delivery?) -> Int {
        switch delivery {
        case .none: return 0
        case .sending: return 1
        case .queued: return 2
        case .delivered: return 3
        case .failed: return 4
        case .accepted, .rejected: return 5
        }
    }

    static func later(_ left: Delivery?, _ right: Delivery?) -> Delivery? {
        rank(left) >= rank(right) ? left : right
    }

    /// An owner message's delivery as a new copy of it arrives. The server's
    /// own copy means the server has it, whatever this device last feared.
    static func delivery(_ previous: Message, _ incoming: Message) -> Delivery? {
        if previous.delivery == .failed, !incoming.id.hasPrefix("local-") { return incoming.delivery }
        return later(previous.delivery, incoming.delivery)
    }

    /// Why a refused owner message was refused, as a new copy of it arrives:
    /// the copy's own, else the one already known while it stays refused.
    static func reason(_ previous: Message, _ incoming: Message) -> String? {
        guard incoming.delivery == .rejected else { return nil }
        return incoming.reason ?? previous.reason
    }

    /// What a send says when nothing confirmed it: the connection that carried
    /// it dropped, or the app ended, before Muxscope said whether it took it.
    public static let unconfirmed = "Not confirmed"

    /// Sends still waiting to hear whether Muxscope took them become failed,
    /// for the owner to send again or discard: the connection that carried
    /// them is gone, so no answer will come. Nothing is resent. A copy from
    /// the server, as a reconnect brings one it had, clears the failure.
    /// Returns their client IDs.
    @discardableResult
    public mutating func failUnconfirmed() -> [String] {
        var failed: [String] = []
        for key in Array(messages.keys) {
            guard messages[key]?.contains(where: { $0.from == .owner && $0.delivery == .sending }) == true else { continue }
            for index in messages[key]!.indices where messages[key]![index].from == .owner && messages[key]![index].delivery == .sending {
                messages[key]![index].delivery = .failed
                messages[key]![index].error = Self.unconfirmed
                if let client = messages[key]![index].clientId { failed.append(client) }
            }
        }
        return failed
    }

    /// A local placeholder for a message being sent; `page` is the title of
    /// the page it is sent from.
    public mutating func addOutgoing(
        clientId: String, topic: String?, text: String, kind: MessageKind = .text,
        blobs: [Blob] = [], replyTo: String? = nil, page: String? = nil, marks: [Mark]? = nil, marked: [Blob]? = nil,
        spoken: [Spoken]? = nil, now: Date = Date()
    ) {
        var message = Message(
            id: "local-\(clientId)", topic: topic, from: .owner,
            ts: Int64(now.timeIntervalSince1970 * 1000), kind: kind, text: text,
            replyTo: replyTo, blobs: blobs, clientId: clientId, delivery: .sending)
        message.page = page
        message.marks = marks
        message.marked = marked
        message.spoken = spoken
        upsert(message)
    }

    /// The owner's message a client sent, as a local placeholder or as the server's copy.
    public func sent(clientId: String, in topic: String?) -> Message? {
        messages[Self.key(topic)]?.last { $0.clientId == clientId && $0.from == .owner }
    }

    /// What the agent has said since a message: every agent message after it,
    /// oldest first, without transcript copies.
    public func replies(after id: String, in topic: String?) -> [Message] {
        guard let list = messages[Self.key(topic)], let index = list.lastIndex(where: { $0.id == id }) else {
            return []
        }
        return list[(index + 1)...].filter { $0.from == .agent && !$0.isHistory }
    }

    mutating func confirmSent(clientId: String, id: String) {
        for key in Array(messages.keys) {
            guard var list = messages[key],
                let index = list.firstIndex(where: { $0.clientId == clientId && $0.from == .owner })
            else { continue }
            if list.contains(where: { $0.id == id && $0.clientId != clientId }) { return }
            if list[index].id.hasPrefix("local-") { list[index].id = id }
            // Muxscope took it, whatever this device last feared.
            if list[index].delivery == .failed {
                list[index].delivery = .queued
                list[index].error = nil
            } else {
                list[index].delivery = Self.later(list[index].delivery, .queued)
            }
            list.sort { Self.sortKey($0) < Self.sortKey($1) }
            messages[key] = list
            return
        }
    }

    /// A failed message is only ever resent by the owner, never automatically.
    /// Removes messages the app presents elsewhere, such as a terminal snapshot it showed in a sheet.
    public mutating func remove(_ topic: String?, where matches: (Message) -> Bool) {
        let key = Self.key(topic)
        messages[key]?.removeAll(where: matches)
        if messages[key]?.isEmpty == true { messages[key] = nil }
    }

    public mutating func discard(clientId: String) {
        for key in Array(messages.keys) {
            messages[key]?.removeAll { $0.clientId == clientId && $0.delivery == .failed }
        }
    }

    // MARK: Reading

    public func readMarker(_ topic: String?) -> UInt64 {
        topic.map { topics[$0]?.read ?? 0 } ?? rootRead
    }

    public mutating func markRead(_ topic: String?, upto: UInt64) {
        if let topic {
            if let current = topics[topic]?.read, upto > current { topics[topic]?.read = upto }
        } else if upto > rootRead {
            rootRead = upto
        }
    }

    /// The marker that would mark everything read, if it is past the current one.
    public func unreadUpto(_ topic: String?) -> UInt64? {
        guard let newest = messages[Self.key(topic)]?.last(where: { $0.from == .agent && $0.numericId > 0 })
        else { return nil }
        return newest.numericId > readMarker(topic) ? newest.numericId : nil
    }

    /// Mark everything read and return the server marker to send, if it advanced.
    public mutating func markAllRead(_ topic: String?) -> UInt64? {
        guard let upto = unreadUpto(topic) else { return nil }
        markRead(topic, upto: upto)
        return upto
    }

    public func unread(_ topic: String?) -> Int {
        let read = readMarker(topic)
        var count = 0
        // Lists are in ID order: everything before the first read message is read.
        for message in (messages[Self.key(topic)] ?? []).reversed() {
            let id = message.numericId
            if id > 0 && id <= read { break }
            if message.from == .agent && !message.isHistory && id > read { count += 1 }
        }
        return count
    }

    /// Unread across the chats that notify, as the app icon counts them:
    /// agent chats and Master, without muted ones; the root command chat is
    /// not shown.
    public var totalUnread: Int {
        UnreadTotal.of(topics.values.map { (unread($0.id), $0.muted) })
    }

    public func latest(_ topic: String?) -> Message? {
        messages[Self.key(topic)]?.last
    }

    public func activity(_ topic: Topic) -> Int64 {
        latest(topic.id)?.ts ?? topic.createdMs
    }

    // MARK: Tree and search

    static func priority(_ state: AgentState) -> Int {
        switch state {
        case .approval: return 0
        case .question: return 1
        case .running, .starting: return 2
        case .idle: return 3
        case .unknown: return 4
        case .exited: return 5
        }
    }

    /// Chats by project. Without `exited`, chats of exited agents are left out,
    /// and so are projects that only have those.
    /// Chats in `starting` the server still lists as exited, as one this
    /// device has just resumed, show as starting.
    /// A team's members are shown beneath their manager, wherever they run,
    /// and not again in their own project; with their manager not shown,
    /// they are where they would be without a team. With `project`, only that
    /// project's chats and the members of its managers.
    public func tree(filter: String = "", exited: Bool = true, starting: Set<String> = [], project: String? = nil) -> Tree {
        Tree(
            topics: topics, groups: groups, activity: activity, filter: filter, exited: exited, starting: starting,
            project: project)
    }

    /// The project a chat runs in, as its section is titled.
    public func projectName(_ topic: Topic) -> String {
        Tree.projectName(topic, groups: groups)
    }

    /// Whether `topic` is in `manager`'s team at any depth, so it cannot
    /// manage `manager` without a cycle.
    public func under(_ topic: String, _ manager: String) -> Bool {
        var seen: Set<String> = []
        var current = topic
        while let above = topics[current]?.managedBy, seen.insert(above).inserted {
            if above == manager { return true }
            current = above
        }
        return false
    }

    public func displayName(_ topic: String?) -> String {
        topic.flatMap { topics[$0]?.title } ?? "Muxscope"
    }
}

extension Tree {
    /// The chats of `topics` by project, as `ChatState.tree` describes,
    /// ordered by `activity`.
    init(
        topics: [String: Topic], groups: [String: ProjectGroup], activity: (Topic) -> Int64, filter: String,
        exited: Bool, starting: Set<String>, project: String?
    ) {
        let query = filter.trimmingCharacters(in: .whitespaces).lowercased()
        let shown = topics.values.map { topic in
            guard topic.state == .exited, starting.contains(topic.id) else { return topic }
            var resumed = topic
            resumed.state = .starting
            return resumed
        }
        let visible = shown.filter { topic in
            guard exited || topic.state != .exited || topic.master else { return false }
            return query.isEmpty || topic.title.lowercased().contains(query)
                || (topic.group.flatMap { groups[$0]?.name.lowercased().contains(query) } ?? false)
        }
        let master = visible.filter(\.master).max { activity($0) < activity($1) }
        var shownChats = Dictionary(visible.filter { !$0.master }.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        var managers = Self.managers(of: shownChats)
        if let project {
            // The project's chats, and beneath them their teams at any depth.
            let all = shownChats
            shownChats = all.filter { Self.projectName($0.value, groups: groups) == project }
            var added = true
            while added {
                added = false
                for (id, topic) in all where shownChats[id] == nil {
                    if let manager = managers[id], shownChats[manager] != nil {
                        shownChats[id] = topic
                        added = true
                    }
                }
            }
            managers = Self.managers(of: shownChats)
        }
        var members: [String: [Topic]] = [:]
        for topic in shownChats.values {
            if let manager = managers[topic.id] { members[manager, default: []].append(topic) }
        }
        func order(_ left: Topic, _ right: Topic) -> Bool {
            let (lp, rp) = (ChatState.priority(left.state), ChatState.priority(right.state))
            if lp != rp { return lp < rp }
            let (la, ra) = (activity(left), activity(right))
            if la != ra { return la > ra }
            return left.id < right.id
        }
        // Beneath the deepest level, the rest of a team shows at that level.
        func beneath(_ topic: Topic, depth: Int) -> [TreeRow] {
            let team = (members[topic.id] ?? []).sorted(by: order)
            guard depth < Self.deepest else {
                func everyone(_ id: String) -> [Topic] {
                    (members[id] ?? []).flatMap { [$0] + everyone($0.id) }
                }
                return everyone(topic.id).sorted(by: order).map { TreeRow(topic: $0) }
            }
            return team.map { TreeRow(topic: $0, team: beneath($0, depth: depth + 1)) }
        }
        let heads = shownChats.values.filter { managers[$0.id] == nil }
        let byGroup = Dictionary(grouping: heads) { $0.group ?? "" }
        var sections = byGroup.map { group, topics -> TreeSection in
            let rows = topics.sorted(by: order).map { TreeRow(topic: $0, team: beneath($0, depth: 1)) }
            return TreeSection(id: group.isEmpty ? "ungrouped" : group, title: groups[group]?.name ?? "Other", rows: rows)
        }
        sections.sort { left, right in
            let la = left.topics.map(activity).max() ?? 0
            let ra = right.topics.map(activity).max() ?? 0
            if la != ra { return la > ra }
            return left.title < right.title
        }
        self.init(master: master, sections: sections)
    }

    /// The project a chat runs in, as its section is titled.
    static func projectName(_ topic: Topic, groups: [String: ProjectGroup]) -> String {
        topic.group.flatMap { groups[$0]?.name } ?? "Other"
    }

    /// How many levels of teams a list nests; deeper members show at the last.
    public static let deepest = 8

    /// Each shown chat's shown manager, by chat, at any depth. A chat whose
    /// managers lead back to it, which the worker never makes, has none.
    static func managers(of chats: [String: Topic]) -> [String: String] {
        var managers: [String: String] = [:]
        for topic in chats.values {
            guard let id = topic.managedBy, id != topic.id, chats[id] != nil else { continue }
            managers[topic.id] = id
        }
        let looping = managers.keys.filter { start in
            var seen: Set<String> = []
            var current = start
            while let above = managers[current] {
                if above == start { return true }
                guard seen.insert(above).inserted else { return false }
                current = above
            }
            return false
        }
        for id in looping { managers[id] = nil }
        return managers
    }
}

/// An agent chat's messages waiting for the end of the agent's turn.
public struct MessageQueue: Codable, Equatable, Sendable {
    public struct Item: Codable, Equatable, Sendable, Identifiable {
        public var id: String
        public var text: String

        public init(id: String, text: String) {
            self.id = id
            self.text = text
        }
    }

    public var topic: String
    public var items: [Item]
    /// The item handed to the agent whose turn is still going.
    public var sending: String?
    /// A refused message stopped the queue until the owner resumes it.
    public var paused: Bool

    init(wire: WireQueue) {
        topic = wire.topic
        items = wire.items.map { Item(id: $0.id, text: $0.text) }
        sending = wire.sending
        paused = wire.paused
    }
}
