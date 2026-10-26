import Foundation

/// Side effects of applying a server frame, for the UI layer to act on.
public enum Effect: Equatable, Sendable {
    case paired(device: String, token: String)
    case rejected(code: String, message: String)
    case toast(String)
    case sendFailed(clientId: String, message: String)
    case sent(clientId: String, id: String)
    case incoming(Message)
    case blob(id: String, mime: String, data: Data, fileName: String?)
    case tasks(TaskList)
    case requestFailed(request: String, message: String)
    case result(RequestResult)
    case pushRegistered
    case resynced
}

/// The reply to a schedule or task request.
public struct RequestResult: Equatable, Sendable {
    public var request: String
    public var ok: Bool
    public var value: JSON = .null
    public var message: String?
    /// The request reached Muxscope but nobody knows whether it took effect.
    public var uncertain = false

    public init(request: String, ok: Bool, value: JSON = .null, message: String? = nil, uncertain: Bool = false) {
        self.request = request
        self.ok = ok
        self.value = value
        self.message = message
        self.uncertain = uncertain
    }
}

public struct TreeSection: Equatable, Sendable, Identifiable {
    public var id: String
    public var title: String
    public var topics: [Topic]
}

public struct Tree: Equatable, Sendable {
    public var master: Topic?
    public var sections: [TreeSection]
}

public struct SearchHit: Equatable, Sendable, Identifiable {
    public var topic: String?
    public var message: Message
    public var id: String { message.id }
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
    public var device: String?
    /// Messages queued per agent chat for after the agent's turn, as the server holds them.
    public var queues: [String: MessageQueue] = [:]
    /// Queued messages a server restart dropped before they were sent, kept so
    /// the owner can choose to queue them again.
    public var droppedQueues: [String: [MessageQueue.Item]] = [:]

    public init() {}

    enum CodingKeys: String, CodingKey {
        case epoch, seq, groups, topics, messages, rootRead, personalHub, narration, narrationRewrite, device, queues
        case droppedQueues
    }

    /// Saved state from an older version lacks newer fields; they start empty
    /// instead of discarding the device's history.
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        epoch = try values.decodeIfPresent(String.self, forKey: .epoch) ?? ""
        seq = try values.decodeIfPresent(UInt64.self, forKey: .seq) ?? 0
        groups = try values.decodeIfPresent([String: ProjectGroup].self, forKey: .groups) ?? [:]
        topics = try values.decodeIfPresent([String: Topic].self, forKey: .topics) ?? [:]
        messages = (try values.decodeIfPresent([String: [Message]].self, forKey: .messages) ?? [:])
            .mapValues { $0.filter { !$0.isDeliveryFraming } }
        rootRead = try values.decodeIfPresent(UInt64.self, forKey: .rootRead) ?? 0
        personalHub = try values.decodeIfPresent(Bool.self, forKey: .personalHub) ?? false
        narration = try values.decodeIfPresent(Bool.self, forKey: .narration) ?? false
        narrationRewrite = try values.decodeIfPresent(Bool.self, forKey: .narrationRewrite) ?? false
        device = try values.decodeIfPresent(String.self, forKey: .device)
        queues = try values.decodeIfPresent([String: MessageQueue].self, forKey: .queues) ?? [:]
        droppedQueues = try values.decodeIfPresent([String: [MessageQueue.Item]].self, forKey: .droppedQueues) ?? [:]
    }

    public static func key(_ topic: String?) -> String { topic ?? rootKey }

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
            applySnapshot(frame)
            return [.resynced]
        case "welcome":
            epoch = frame["epoch"].string ?? epoch
            device = frame["device"].string ?? device
            personalHub = frame["personal_hub"].bool ?? personalHub
            narration = frame["narration"].bool ?? false
            narrationRewrite = frame["narration_rewrite"].bool ?? false
            return []
        case "error":
            let code = frame["code"].string ?? "error"
            let message = frame["message"].string ?? "Request failed"
            if code == "request", let id = frame["id"].string {
                // Refused before it ran: certainly not applied.
                return [.result(RequestResult(request: id, ok: false, message: message))]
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
            updateLocal(clientId: client) {
                $0.delivery = .failed
                $0.error = message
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
        case "narration_result":
            guard let request = frame["request"].string else { return [] }
            let ok = frame["ok"].bool == true
            return [.result(RequestResult(request: request, ok: ok, value: frame, message: ok ? nil : frame["message"].string))]
        case "queue_result":
            guard let request = frame["request"].string else { return [] }
            return [.result(RequestResult(request: request, ok: true, value: frame))]
        case "schedule_result", "task_result", "agents_result":
            guard let request = frame["request"].string else { return [] }
            let ok = frame["ok"].bool == true
            return [
                .result(
                    RequestResult(
                        request: request, ok: ok, value: frame["value"],
                        message: ok ? nil : frame["message"].string ?? "Request failed",
                        uncertain: frame["uncertain"].bool == true))
            ]
        case "push_registered":
            return [.pushRegistered]
        case "pong":
            return []
        default:
            guard let seq = frame["seq"].number.map({ UInt64($0) }) else { return [] }
            if seq <= self.seq { return [] }
            self.seq = seq
            return applyEvent(frame)
        }
    }

    mutating func applySnapshot(_ frame: JSON) {
        let restarted = frame["epoch"].string != epoch
        var queues: [String: MessageQueue] = [:]
        for value in frame["queues"].array ?? [] {
            if let queue = MessageQueue(json: value) { queues[queue.topic] = queue }
        }
        if restarted {
            // Items the old server still held were never sent: it would have removed them.
            for (topic, old) in self.queues where !old.items.isEmpty && queues[topic] == nil {
                droppedQueues[topic, default: []] += old.items
            }
        }
        self.queues = queues
        epoch = frame["epoch"].string ?? ""
        seq = frame["seq"].number.map { UInt64($0) } ?? 0
        device = frame["device"].string ?? device
        personalHub = frame["personal_hub"].bool ?? personalHub
        narration = frame["narration"].bool ?? false
        narrationRewrite = frame["narration_rewrite"].bool ?? false
        groups = [:]
        for group in frame["groups"].array ?? [] {
            if let id = group["id"].string, let name = group["name"].string {
                groups[id] = ProjectGroup(id: id, name: name)
            }
        }
        var topics: [String: Topic] = [:]
        for value in frame["topics"].array ?? [] {
            guard var topic = Topic(json: value) else { continue }
            topic.read = max(topic.read, self.topics[topic.id]?.read ?? 0)
            topics[topic.id] = topic
        }
        // Topics missing from a snapshot were deleted on the server.
        for key in messages.keys where key != Self.rootKey && topics[key] == nil {
            messages[key] = nil
        }
        self.topics = topics
        rootRead = max(rootRead, UInt64(frame["root_read"].id ?? "0") ?? 0)
        for value in frame["messages"].array ?? [] {
            if let message = Message(json: value) { upsert(message) }
        }
    }

    mutating func applyEvent(_ frame: JSON) -> [Effect] {
        switch frame["type"].string {
        case "queue":
            if let queue = MessageQueue(json: frame) {
                queues[queue.topic] = queue.items.isEmpty && queue.sending == nil && !queue.paused ? nil : queue
            }
        case "group":
            if let id = frame["group"]["id"].string, let name = frame["group"]["name"].string {
                groups[id] = ProjectGroup(id: id, name: name)
            }
        case "topic":
            if var topic = Topic(json: frame["topic"]) {
                topic.read = max(topic.read, topics[topic.id]?.read ?? 0)
                topics[topic.id] = topic
            }
        case "topic_deleted":
            if let id = frame["topic"].string {
                topics[id] = nil
                messages[id] = nil
            }
        case "message":
            guard let message = Message(json: frame["message"]) else { return [] }
            let isNew = find(message.topic, id: message.id) == nil
            upsert(message)
            if message.from == .agent && isNew && !message.isBlank && !message.isHistory {
                return [.incoming(message)]
            }
        case "edit":
            if let message = Message(json: frame["message"]) { upsert(message) }
        case "buttons_cleared":
            if let id = frame["id"].id {
                update(frame["topic"].string, id: id) { $0.buttons = [] }
            }
        case "outcome":
            if let id = frame["id"].id, let outcome = Outcome(rawValue: frame["outcome"].string ?? "") {
                update(frame["topic"].string, id: id) {
                    $0.delivery = outcome == .accepted ? .accepted : .rejected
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

    // MARK: Messages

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

    /// The agent's transcript records a voice note as the text it was
    /// transcribed to, and each response of a progress message on its own.
    static func sameContent(_ a: Message, _ b: Message) -> Bool {
        guard a.from == b.from else { return false }
        let other = shown(b)
        return shown(a).contains(where: other.contains)
    }

    static func shown(_ message: Message) -> [String] {
        guard message.format == .progress else { return [spoken(message)] }
        return message.text.components(separatedBy: "\u{2029}")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    static func spoken(_ message: Message) -> String {
        let text = message.kind == .voice ? message.transcript ?? message.text : message.text
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func sortKey(_ message: Message) -> UInt64 {
        message.numericId > 0 ? message.numericId : UInt64(max(message.ts, 0)) * 1000 + 999
    }

    /// Insert or replace by ID; owner echoes replace their local placeholder.
    public mutating func upsert(_ incoming: Message) {
        let key = Self.key(incoming.topic)
        var list = messages[key] ?? []
        var message = incoming
        // Nothing to show; an edit that empties a message removes it.
        if message.isBlank {
            list.removeAll { $0.id == message.id }
            messages[key] = list.isEmpty ? nil : list
            return
        }
        if message.isDeliveryFraming { return }
        // Transcript history and live delivery can carry the same message.
        if message.isHistory {
            if list.contains(where: { !$0.isHistory && Self.sameContent($0, message) }) {
                // A corrected copy of a history message that matches a live one
                // also retires the earlier copy.
                list.removeAll { $0.id == message.id && $0.isHistory }
                messages[key] = list.isEmpty ? nil : list
                return
            }
        } else {
            list.removeAll { $0.isHistory && Self.sameContent($0, message) }
        }
        if let index = list.firstIndex(where: { $0.id == message.id }) {
            let previous = list[index]
            if message.from == .owner {
                message.delivery = Self.later(previous.delivery, message.delivery)
            }
            list[index] = message
        } else if message.from == .owner, let client = message.clientId,
            let index = list.firstIndex(where: { $0.clientId == client && $0.from == .owner })
        {
            message.delivery = Self.later(list[index].delivery, message.delivery)
            list.remove(at: index)
            list.append(message)
        } else {
            list.append(message)
        }
        list.sort { Self.sortKey($0) < Self.sortKey($1) }
        if list.count > Self.maxMessages { list.removeFirst(list.count - Self.maxMessages) }
        messages[key] = list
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

    /// A local placeholder for a message being sent.
    public mutating func addOutgoing(
        clientId: String, topic: String?, text: String, kind: MessageKind = .text,
        blobs: [Blob] = [], replyTo: String? = nil, now: Date = Date()
    ) {
        upsert(
            Message(
                id: "local-\(clientId)", topic: topic, from: .owner,
                ts: Int64(now.timeIntervalSince1970 * 1000), kind: kind, text: text,
                replyTo: replyTo, blobs: blobs, clientId: clientId, delivery: .sending))
    }

    mutating func confirmSent(clientId: String, id: String) {
        for key in Array(messages.keys) {
            guard var list = messages[key],
                let index = list.firstIndex(where: { $0.clientId == clientId && $0.from == .owner })
            else { continue }
            if list.contains(where: { $0.id == id && $0.clientId != clientId }) { return }
            if list[index].id.hasPrefix("local-") { list[index].id = id }
            list[index].delivery = Self.later(list[index].delivery, .queued)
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

    /// Mark everything read and return the server marker to send, if it advanced.
    public mutating func markAllRead(_ topic: String?) -> UInt64? {
        guard let newest = messages[Self.key(topic)]?.last(where: { $0.from == .agent && $0.numericId > 0 })
        else { return nil }
        guard newest.numericId > readMarker(topic) else { return nil }
        markRead(topic, upto: newest.numericId)
        return newest.numericId
    }

    public func unread(_ topic: String?) -> Int {
        let read = readMarker(topic)
        return messages[Self.key(topic)]?.filter { $0.from == .agent && !$0.isHistory && $0.numericId > read }.count ?? 0
    }

    /// Unread across agent chats and Master; the root command chat is not shown.
    public var totalUnread: Int {
        topics.keys.reduce(0) { $0 + unread($1) }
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
        case .running: return 2
        case .idle: return 3
        case .unknown: return 4
        case .exited: return 5
        }
    }

    /// Chats by project. Without `exited`, chats of exited agents are left out,
    /// and so are projects that only have those.
    public func tree(filter: String = "", exited: Bool = true) -> Tree {
        let query = filter.trimmingCharacters(in: .whitespaces).lowercased()
        let visible = topics.values.filter { topic in
            guard exited || topic.state != .exited || topic.master else { return false }
            return query.isEmpty || topic.name.lowercased().contains(query)
                || (topic.group.flatMap { groups[$0]?.name.lowercased().contains(query) } ?? false)
        }
        let master = visible.filter(\.master).max { activity($0) < activity($1) }
        let others = visible.filter { !$0.master }
        let byGroup = Dictionary(grouping: others) { $0.group ?? "" }
        var sections = byGroup.map { group, topics -> TreeSection in
            let sorted = topics.sorted { left, right in
                let (lp, rp) = (Self.priority(left.state), Self.priority(right.state))
                if lp != rp { return lp < rp }
                let (la, ra) = (activity(left), activity(right))
                if la != ra { return la > ra }
                return left.id < right.id
            }
            return TreeSection(
                id: group.isEmpty ? "ungrouped" : group,
                title: groups[group]?.name ?? "Other", topics: sorted)
        }
        sections.sort { left, right in
            let la = left.topics.map(activity).max() ?? 0
            let ra = right.topics.map(activity).max() ?? 0
            if la != ra { return la > ra }
            return left.title < right.title
        }
        return Tree(master: master, sections: sections)
    }

    public func search(_ query: String, limit: Int = 50) -> [SearchHit] {
        let query = query.trimmingCharacters(in: .whitespaces)
        guard query.count >= 2 else { return [] }
        var hits: [SearchHit] = []
        for (key, list) in messages {
            if key != Self.rootKey && topics[key] == nil { continue }
            for message in list
            where (message.text + "\n" + (message.transcript ?? "")).range(
                of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil
            {
                hits.append(SearchHit(topic: key.isEmpty ? nil : key, message: message))
            }
        }
        hits.sort { $0.message.ts > $1.message.ts }
        return Array(hits.prefix(limit))
    }

    public func displayName(_ topic: String?) -> String {
        guard let topic, let value = topics[topic] else { return "Muxscope" }
        return value.title(in: value.group.flatMap { groups[$0]?.name })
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

    init?(json: JSON) {
        guard let topic = json["topic"].string else { return nil }
        self.topic = topic
        items = (json["items"].array ?? []).compactMap { item in
            guard let id = item["id"].string, let text = item["text"].string else { return nil }
            return Item(id: id, text: text)
        }
        sending = json["sending"].string
        paused = json["paused"].bool ?? false
    }
}
