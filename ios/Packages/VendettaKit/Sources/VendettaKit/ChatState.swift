import Foundation

/// Side effects of applying a server frame, for the UI layer to act on.
public enum Effect: Equatable, Sendable {
    case paired(device: String, token: String)
    case rejected(code: String, message: String)
    /// `warning`: the press it answers did nothing, or its outcome is unknown.
    case toast(String, warning: Bool = false)
    /// `reason` is the refusal's code, such as `starting`: the chat's agent is still starting.
    case sendFailed(clientId: String, message: String, reason: String? = nil)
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
    /// Ask for a chat's messages before `before`, as `older`: the owner
    /// scrolled up to the oldest held, or a snapshot left a gap the server fills.
    case older(topic: String?, before: String)
    /// A chat another person shared is gone here: the share ended, its role
    /// no longer covers it, or its sharer deleted it.
    case unshared(topic: String, project: String, by: String)
    /// A sandbox changed state: the sandbox projects shown are read again.
    case sandboxesChanged
    /// A project record changed (its name, colour, default place, or
    /// checkouts): the projects are read again.
    case projectsChanged
    /// The people on this host, the shares, or the jobs, each pushed whole:
    /// kept by the app apart from the chats, so they redraw only what shows them.
    case people(People)
    /// `people_overview` as the app plugin pushes it: People, a person, and each project's sharing.
    case peopleOverview(JSON)
    case shares(WireShares)
    case jobs(Jobs)
}

/// The reply to a schedule or task request.
public struct RequestResult: Equatable, Sendable {
    public var request: String
    public var ok: Bool
    public var value: JSON = .null
    public var message: String?
    /// The request reached Vendetta but nobody knows whether it took effect.
    public var uncertain = false
    /// Why the worker refused it for a sandbox; `message` says so for
    /// people. Nothing reached the sandbox, so it is never uncertain.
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
    /// At the top of its own project, a member none of whose managers run
    /// there: its oldest manager's chat, which the row's "Managed by" opens.
    public var managedBy: String?
    /// Beneath a manager in another project than its own: the row shows its project.
    public var elsewhere: Bool
    public var id: String { topic.id }

    /// Everyone beneath it at any depth, each manager followed by its own,
    /// each once though listed beneath several of its managers.
    public var members: [Topic] { team.flatMap { [$0.topic] + $0.members }.once }

    public init(topic: Topic, team: [TreeRow] = [], managedBy: String? = nil, elsewhere: Bool = false) {
        self.topic = topic
        self.team = team
        self.managedBy = managedBy
        self.elsewhere = elsewhere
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
    /// A sandbox project listed with no agents yet: how its sandbox is.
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

    /// Every chat it shows, each manager followed by its members, each once.
    public var topics: [Topic] { rows.flatMap { [$0.topic] + $0.members }.once }
}

extension Array where Element == Topic {
    /// Each chat at its first place only.
    public var once: [Topic] {
        var seen: Set<String> = []
        return filter { seen.insert($0.id).inserted }
    }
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

/// The app's synchronized view of the server, merged into local history: a
/// copy of what the app's one Rust chat engine (`ChatEngine`) holds. Every
/// change goes through the engine, which says what it changed; only those
/// chats, topics, and messages change here, in place. A copy that changes on
/// its own takes a copy of the engine first, so copies stay values.
public struct ChatState: Codable, Equatable, Sendable {
    public static let rootKey = ""

    public var epoch = ""
    public var seq: UInt64 = 0
    public internal(set) var groups: [String: ProjectGroup] = [:]
    public internal(set) var topics: [String: Topic] = [:]
    public internal(set) var messages: [String: [Message]] = [:]
    public internal(set) var rootRead: UInt64 = 0
    public var personalHub = false
    /// The server reads replies aloud with a voice service.
    public var narration = false
    /// The server rewrites replies for listening, so it wants them whole.
    public var narrationRewrite = false
    /// Vendetta can transcribe voice, which spoken mark notes need.
    public var transcription = false
    /// The most voice one send carries, in seconds, as the server last said;
    /// nil until it has.
    public var voiceMaxSeconds: Int?
    public var device: String?
    /// Messages queued per agent chat for after the agent's turn, as the server holds them.
    public internal(set) var queues: [String: MessageQueue] = [:]
    /// Queued messages a server restart dropped before they were sent, kept so
    /// the owner can choose to queue them again.
    public internal(set) var droppedQueues: [String: [MessageQueue.Item]] = [:]
    /// Each chat's Progress, by topic, while its agent has a plan.
    public internal(set) var progress: [String: WireProgress] = [:]
    /// Every project file, as the server last listed or pushed them; asked
    /// for again on each connection, so never saved.
    public var projectFiles = ProjectFiles()
    /// This device's person is the admin, whose devices manage people.
    public var admin = false
    /// How many messages' copies asked for with `get_message` are still on their way.
    public internal(set) var awaitingCopies = 0

    /// The engine this copy reads; shared by copies until one changes.
    var engine = EngineBox()

    public init() {}

    public static func == (a: ChatState, b: ChatState) -> Bool {
        a.epoch == b.epoch && a.seq == b.seq && a.groups == b.groups && a.topics == b.topics && a.messages == b.messages
            && a.rootRead == b.rootRead && a.personalHub == b.personalHub && a.narration == b.narration
            && a.narrationRewrite == b.narrationRewrite && a.transcription == b.transcription
            && a.voiceMaxSeconds == b.voiceMaxSeconds && a.device == b.device && a.queues == b.queues
            && a.progress == b.progress
            && a.droppedQueues == b.droppedQueues && a.projectFiles == b.projectFiles && a.admin == b.admin
            && a.awaitingCopies == b.awaitingCopies
    }

    public static func key(_ topic: String?) -> String { topic ?? rootKey }

    /// Content keys of the messages held, each as `CONVERSATION/KEY` with its
    /// chat's `fleet_key`, else its id (empty for the root chat), newest first:
    /// a snapshot leaves out transcript history the app already has in that
    /// conversation, never the same text in another chat.
    public func knownKeys(limit: Int = 8000) -> [String] {
        // Only each keyed message's time and keys are sorted, not whole messages.
        var held: [(ts: Int64, same: [String])] = []
        for list in messages.values {
            for message in list {
                guard let same = message.same, !same.isEmpty else { continue }
                let conversation = message.topic.map { topics[$0]?.fleetKey ?? $0 } ?? ""
                held.append((message.ts, same.map { "\(conversation)/\($0)" }))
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

    /// Decodes each element on its own, so one the app cannot read leaves the rest.
    static func each<T: Decodable>(_ json: JSON, _ type: T.Type) -> [T] {
        (json.array ?? []).compactMap { try? $0.decode(type) }
    }

    // MARK: Changes, through the engine

    /// This copy's own engine, copied first when another copy shares it.
    mutating func own() -> ChatEngine {
        if !isKnownUniquelyReferenced(&engine) { engine = EngineBox(engine.engine.copy()) }
        return engine.engine
    }

    /// Applies a server frame.
    @discardableResult
    public mutating func apply(_ frame: JSON) -> [Effect] {
        applying(frame).effects
    }

    /// Applies a server frame, and says what it changed. `text` is the frame
    /// as it arrived, which the engine reads without writing `frame` out again.
    public mutating func applying(_ frame: JSON, text: String? = nil) -> (effects: [Effect], changes: Changes) {
        let report = own().apply(frame: text ?? frame.serialized())
        var changes = take(report)
        let effects = effects(report.effects, frame: frame)
        changes.projectFiles = report.effects.contains { $0.kind == "project_files" }
        return (effects, changes)
    }

    /// Insert or replace by ID; owner echoes replace their local placeholder.
    @discardableResult
    public mutating func upsert(_ incoming: Message) -> Changes {
        upsert(contentsOf: [incoming])
    }

    /// Insert or replace each message in order, as `upsert` does one.
    @discardableResult
    public mutating func upsert<Messages: Sequence>(contentsOf incoming: Messages) -> Changes where Messages.Element == Message {
        take(own().upsert(messages: incoming.map(\.kit)))
    }

    /// What a send says when nothing confirmed it: the connection that carried
    /// it dropped, or the app ended, before Vendetta said whether it took it.
    public static let unconfirmed = "Not confirmed"

    /// Sends still waiting to hear whether Vendetta took them become failed,
    /// for the owner to send again or discard: the connection that carried
    /// them is gone, so no answer will come. A copy from
    /// the server, as a reconnect brings one it had, clears the failure.
    /// Returns their client IDs.
    @discardableResult
    public mutating func failUnconfirmed() -> [String] {
        failingUnconfirmed().clients
    }

    /// As `failUnconfirmed`, but the sends `keep` names stay on their way:
    /// the app sends those once more when it reconnects.
    public mutating func failingUnconfirmed(except keep: [String] = []) -> (clients: [String], changes: Changes) {
        let failed = own().failUnconfirmed(keep: keep)
        return (failed.clients, take(failed.report))
    }

    /// A local placeholder for a message being sent; `page` is the title of
    /// the page it is sent from.
    @discardableResult
    public mutating func addOutgoing(
        clientId: String, topic: String?, text: String, kind: MessageKind = .text,
        blobs: [Blob] = [], replyTo: String? = nil, progressItem: WireProgressItemRef? = nil, page: String? = nil, marks: [Mark]? = nil, marked: [Blob]? = nil,
        spoken: [Spoken]? = nil, pageMarks: [WirePageMarkShown]? = nil, now: Date = Date()
    ) -> Changes {
        var fields: [String: JSON] = [
            "ts": .number(Double(Int64(now.timeIntervalSince1970 * 1000))), "kind": .string(kind.rawValue), "text": .string(text),
        ]
        if let topic { fields["topic"] = .string(topic) }
        if !blobs.isEmpty { fields["blobs"] = .array(blobs.map(\.wire)) }
        if let replyTo { fields["reply_to"] = .string(replyTo) }
        if let progressItem {
            fields["progress_item"] = [
                "plan": .string(progressItem.plan), "item": .string(progressItem.item), "text": .string(progressItem.text),
            ]
        }
        if let page { fields["page"] = .string(page) }
        if let marks { fields["marks"] = .array(marks.map(\.json)) }
        if let marked { fields["marked"] = .array(marked.map(\.wire)) }
        if let spoken { fields["spoken"] = .array(spoken.map(\.wire)) }
        if let pageMarks, let json = try? JSON.parse(String(decoding: JSONEncoder().encode(pageMarks), as: UTF8.self)) {
            fields["page_marks"] = json
        }
        return take(own().addOutgoing(clientId: clientId, outgoing: JSON.object(fields).serialized()))
    }

    /// Removes messages the app presents elsewhere, such as a terminal snapshot it showed in a sheet.
    @discardableResult
    public mutating func remove(_ topic: String?, where matches: (Message) -> Bool) -> Changes {
        let ids = (messages[Self.key(topic)] ?? []).filter(matches).map(\.id)
        guard !ids.isEmpty else { return Changes() }
        return take(own().remove(topic: topic, ids: ids))
    }

    /// Removes a failed message, as the owner discarded it or it goes again under its ID.
    @discardableResult
    public mutating func discard(clientId: String) -> Changes {
        take(own().discard(clientId: clientId))
    }

    /// Forgets the queued messages a server restart dropped from a chat, and returns them.
    public mutating func forgetDropped(_ topic: String) -> (items: [MessageQueue.Item], changes: Changes) {
        let items = droppedQueues[topic] ?? []
        return (items, take(own().forgetDropped(topic: topic)))
    }

    /// Asks for the chat's messages before the oldest held, as the owner
    /// scrolls up to it: an `older` effect when the server holds older ones
    /// and none are on their way.
    public mutating func loadOlder(_ topic: String?) -> (effects: [Effect], changes: Changes) {
        let report = own().loadOlder(topic: topic)
        let changes = take(report)
        return (effects(report.effects, frame: .null), changes)
    }

    /// The server holds older messages of the chat than those held.
    public func hasOlder(_ topic: String?) -> Bool { engine.engine.hasOlder(topic: topic) }

    /// The chat's older messages are on their way.
    public func loadingOlder(_ topic: String?) -> Bool { engine.engine.loadingOlder(topic: topic) }

    @discardableResult
    public mutating func markRead(_ topic: String?, upto: UInt64) -> Changes {
        take(own().markRead(topic: topic, upto: upto))
    }

    /// Mark everything read and return the server marker to send, if it advanced.
    public mutating func markAllRead(_ topic: String?) -> UInt64? {
        let marked = own().markAllRead(topic: topic)
        take(marked.report)
        return marked.upto
    }

    // MARK: Messages

    public func find(_ topic: String?, id: String) -> Message? {
        messages[Self.key(topic)]?.first { $0.id == id }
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

    // MARK: Reading

    public func readMarker(_ topic: String?) -> UInt64 {
        topic.map { topics[$0]?.read ?? 0 } ?? rootRead
    }

    /// The marker that would mark everything read, if it is past the current one.
    public func unreadUpto(_ topic: String?) -> UInt64? {
        guard let newest = messages[Self.key(topic)]?.last(where: { $0.from == .agent && $0.numericId > 0 })
        else { return nil }
        return newest.numericId > readMarker(topic) ? newest.numericId : nil
    }

    public func unread(_ topic: String?) -> Int {
        let read = readMarker(topic)
        var count = 0
        // Lists are in ID order: everything before the first read message is read.
        for message in (messages[Self.key(topic)] ?? []).reversed() {
            let id = message.numericId
            if id > 0 && id <= read { break }
            // A Progress card or update, or a quiet message, counts as read.
            let progress = message.format == .progressCard || message.format == .progressUpdate
            if message.from == .agent && !message.isHistory && message.quiet != true && !progress && id > read { count += 1 }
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
        case .running, .starting, .teamWorking: return 2
        case .limited: return 3
        case .idle: return 4
        case .unknown: return 5
        case .exited: return 6
        }
    }

    /// Chats by project. Without `exited`, chats of exited agents are left out,
    /// and so are projects that only have those, but for one with unread
    /// messages the badge counts, listed until they are read.
    /// Chats in `starting` the server still lists as exited, as one this
    /// device has just resumed, show as starting.
    /// A team's members are shown beneath their manager, wherever they run,
    /// and not again in their own project; with their manager not shown,
    /// they are where they would be without a team. With `project`, only that
    /// project's chats and the members of its managers.
    public func tree(filter: String = "", exited: Bool = true, starting: Set<String> = [], project: String? = nil) -> Tree {
        Tree(
            topics: topics, groups: groups, activity: activity, unread: { !$0.muted && unread($0.id) > 0 },
            filter: filter, exited: exited, starting: starting, project: project)
    }

    /// The chats Mark as Read covers, each once: each of `chats` with its
    /// team at any depth, wherever its members run, and each of `projects`
    /// as entering it shows it, exited and muted chats included.
    public func readCovers(chats: [String] = [], projects: [String] = []) -> [String] {
        treeReadCovers(topics: kitTopics(), groups: kitGroups(), chats: chats, projects: projects)
    }

    /// What Mark all as read covers, each once, as the shared kit says: every
    /// chat, the Master first, then as home lists them with exited chats shown.
    public func readAll() -> [String] {
        treeReadAll(topics: kitTopics(), groups: kitGroups())
    }

    private func kitTopics() -> [KitTreeTopic] {
        topics.values.sorted { $0.id < $1.id }.map {
            KitTreeTopic(
                id: $0.id, title: $0.title, state: $0.state.rawValue, group: $0.group, master: $0.master,
                managers: $0.managers, activity: activity($0), declared: $0.declared != nil, start: $0.start != nil)
        }
    }

    private func kitGroups() -> [KitGroup] { groups.values.map { KitGroup(id: $0.id, title: $0.name) } }

    /// The project a chat runs in, as its section is titled.
    public func projectName(_ topic: Topic) -> String {
        Tree.projectName(topic, groups: groups)
    }

    /// Whether `topic` is in `manager`'s team at any depth, through any of
    /// its managers, so it cannot manage `manager` without a cycle.
    public func under(_ topic: String, _ manager: String) -> Bool {
        Tree.under(topic, manager, topics: topics)
    }

    /// The chat's name as lists show it.
    public func displayName(_ topic: String?) -> String {
        topic.flatMap { topics[$0]?.title } ?? "Vendetta"
    }
}

extension Tree {
    /// Whether `topic` is in `manager`'s team at any depth among `topics`.
    static func under(_ topic: String, _ manager: String, topics: [String: Topic]) -> Bool {
        var seen: Set<String> = []
        var stack = topics[topic]?.managers ?? []
        while let above = stack.popLast() {
            if above == manager { return true }
            if seen.insert(above).inserted { stack += topics[above]?.managers ?? [] }
        }
        return false
    }
}

extension Tree {
    /// The chats of `topics` by project, as `ChatState.tree` describes,
    /// ordered by `activity`.
    init(
        topics: [String: Topic], groups: [String: ProjectGroup], activity: (Topic) -> Int64,
        unread: (Topic) -> Bool = { _ in false }, filter: String, exited: Bool, starting: Set<String>, project: String?
    ) {
        let list = Array(topics.values)
        let built = treeBuild(
            topics: list.map {
                KitTreeTopic(
                    id: $0.id, title: $0.title, state: $0.state.rawValue, group: $0.group, master: $0.master,
                    managers: $0.managers, activity: activity($0), declared: $0.declared != nil, start: $0.start != nil,
                    unread: unread($0), place: $0.place)
            },
            groups: groups.values.map { KitGroup(id: $0.id, title: $0.name) }, filter: filter, exited: exited,
            starting: Array(starting), project: project)
        let shown = list.map { topic in
            guard topic.state == .exited, starting.contains(topic.id) else { return topic }
            var resumed = topic
            resumed.state = .starting
            return resumed
        }
        self.init(master: built.master.map { shown[Int($0)] }, sections: built.sections.map { TreeSection(kit: $0, topics: shown) })
    }

    /// The tree as the kit reads it: rows by index into `topics`, which come
    /// back with it, and each row's `managedBy` by the same index.
    func kit() -> (tree: KitTree, topics: [Topic], managers: [String?]) {
        var topics: [Topic] = master.map { [$0] } ?? []
        var managers: [String?] = master.map { _ in [nil] } ?? []
        let sections = sections.map { section in
            KitTreeSection(
                id: section.id, title: section.title,
                rows: section.flat.map { row in
                    topics.append(row.topic)
                    managers.append(row.managedBy)
                    return KitTreeRow(topic: UInt32(topics.count - 1), depth: UInt32(row.depth), elsewhere: row.elsewhere)
                })
        }
        return (KitTree(master: master == nil ? nil : 0, sections: sections), topics, managers)
    }

    init(kit tree: KitTree, topics: [Topic], managers: [String?]? = nil) {
        self.init(
            master: tree.master.map { topics[Int($0)] },
            sections: tree.sections.map { TreeSection(kit: $0, topics: topics, managers: managers) })
    }

    /// The project a chat runs in, as its section is titled.
    static func projectName(_ topic: Topic, groups: [String: ProjectGroup]) -> String {
        topic.group.flatMap { groups[$0]?.name } ?? "Other"
    }

    /// How many levels of teams a list nests; deeper members show at the last.
    public static let deepest = 8
}

extension TreeSection {
    /// Rows nested from the kit's, each with how deep it is listed.
    init(kit section: KitTreeSection, topics: [Topic], managers: [String?]? = nil) {
        self.init(id: section.id, title: section.title, rows: Self.nested(section.rows, topics: topics, managers: managers))
    }

    /// `managers`, by the rows' topic indexes, gives back the `managedBy` of
    /// rows that went to the kit and back; without, the kit's own index names it.
    static func nested(_ rows: [KitTreeRow], topics: [Topic], managers: [String?]? = nil) -> [TreeRow] {
        var index = 0
        func level(_ depth: UInt32) -> [TreeRow] {
            var found: [TreeRow] = []
            while index < rows.count, rows[index].depth == depth {
                let row = rows[index]
                let topic = topics[Int(row.topic)]
                let managedBy = managers.map { $0[Int(row.topic)] } ?? row.managedBy.map { topics[Int($0)].id }
                index += 1
                found.append(TreeRow(topic: topic, team: level(depth + 1), managedBy: managedBy, elsewhere: row.elsewhere))
            }
            return found
        }
        return level(rows.first?.depth ?? 0)
    }

    /// Every row in order with how deep it is and its marks.
    var flat: [(topic: Topic, depth: Int, managedBy: String?, elsewhere: Bool)] {
        func walk(_ rows: [TreeRow], _ depth: Int) -> [(topic: Topic, depth: Int, managedBy: String?, elsewhere: Bool)] {
            rows.flatMap { [($0.topic, depth, $0.managedBy, $0.elsewhere)] + walk($0.team, depth + 1) }
        }
        return walk(rows, 0)
    }

    /// Its rows as the kit reads them, with their topics and, by the same
    /// index, each row's `managedBy`.
    var kit: (rows: [KitTreeRow], topics: [Topic], managers: [String?]) {
        let flat = flat
        return (
            flat.enumerated().map { KitTreeRow(topic: UInt32($0.offset), depth: UInt32($0.element.depth), elsewhere: $0.element.elsewhere) },
            flat.map(\.topic), flat.map(\.managedBy)
        )
    }

    /// A project page's teams: those with anyone still running or declared by a file, then those that ended, each whole.
    public var liveAndEnded: (live: [TreeRow], ended: [TreeRow]) {
        let (rows, topics, managers) = kit
        let split = treeLiveAndEnded(rows: rows, alive: topics.map { $0.state != .exited || $0.declared != nil || $0.start != nil })
        return (Self.nested(split.live, topics: topics, managers: managers), Self.nested(split.ended, topics: topics, managers: managers))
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

        /// The text as the queue shows it: without the references block.
        public var shown: String { MentionLink.shown(text)?.text ?? text }

        /// The text to send for an edit of what the queue shows: the edit
        /// with the references block's lines for the names it still has.
        public func edited(_ shown: String) -> String { mentionEdited(queued: text, edited: shown) }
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
