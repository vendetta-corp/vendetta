import Foundation

/// Side effects of applying a server frame, for the UI layer to act on.
public enum Effect: Equatable, Sendable {
    case paired(device: String, token: String)
    case rejected(code: String, message: String)
    /// `warning`: the press it answers did nothing, or its outcome is unknown.
    case toast(String, warning: Bool = false)
    case sendFailed(clientId: String, message: String)
    case sent(clientId: String, id: String)
    /// A message the server took nothing of goes again: what waits in its chat goes after this rest.
    case sendAgain(topic: String, afterMs: Int)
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
    /// A project record changed (its name, colour, default place, or
    /// checkouts): the projects are read again.
    case projectsChanged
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
    /// read may be asked again (the kit's `requestKind`).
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
    /// The group it sorts in among its siblings (docs/protocol.md, List order):
    /// a manual reorder moves it only among its group's rows. Rows the kit
    /// builds carry one; rows the app makes, as a declared agent's before its
    /// chat, have none.
    public var band: KitBand?
    public var id: String { topic.id }

    /// Everyone beneath it at any depth, each manager followed by its own,
    /// each once though listed beneath several of its managers.
    public var members: [Topic] { team.flatMap { [$0.topic] + $0.members }.once }

    public init(topic: Topic, team: [TreeRow] = [], managedBy: String? = nil, elsewhere: Bool = false, band: KitBand? = nil) {
        self.topic = topic
        self.team = team
        self.managedBy = managedBy
        self.elsewhere = elsewhere
        self.band = band
    }

    /// Pinned by the owner: the row draws the pin.
    public var pinned: Bool { band == .pinned }

    /// A team one level deep.
    public init(topic: Topic, members: [Topic]) {
        self.init(topic: topic, team: members.map { TreeRow(topic: $0) })
    }
}

public struct TreeSection: Equatable, Sendable, Identifiable {
    public var id: String
    /// What names it apart from every other: a shared project's says its sharer, "groceries · Ana".
    public var title: String
    /// Its own name, which its header shows beside its sharer's mark.
    public var name: String
    public var rows: [TreeRow]
    /// A sandbox project listed with no agents yet: how its sandbox is.
    public var status: ProjectStatus?
    /// Its managers' team strips, by manager, as the kit words them (`withTeams`).
    public var teams: [String: TeamFoldWords.Pair] = [:]

    public init(id: String, title: String, name: String? = nil, rows: [TreeRow], status: ProjectStatus? = nil) {
        self.id = id
        self.title = title
        self.name = name ?? title
        self.rows = rows
        self.status = status
    }

    /// A section where no chat manages another.
    public init(id: String, title: String, topics: [Topic]) {
        self.init(id: id, title: title, rows: topics.map { TreeRow(topic: $0) })
    }

    /// Every chat it shows, each manager followed by its members, each once.
    public var topics: [Topic] { rows.flatMap { [$0.topic] + $0.members }.once }

    /// The sections with their team strips worded, all in one crossing.
    public static func withTeams(_ sections: [TreeSection]) -> [TreeSection] {
        var sections = sections
        for (at, teams) in TeamFoldWords.of(sections.map(\.rows)).enumerated() { sections[at].teams = teams }
        return sections
    }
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

    public init(master: Topic? = nil, sections: [TreeSection] = []) {
        self.master = master
        self.sections = sections
    }
}

public struct SearchHit: Equatable, Sendable, Identifiable {
    public var topic: String?
    public var message: Message
    /// The message as one plain line, as the chat list previews it, from just
    /// before the match when it comes later, as the kit cuts it.
    public var snippet: String
    /// The folded routine run holding it: its ID, for expanding it.
    public var run: String?
    public var id: String { message.id }

    public init(topic: String?, message: Message, snippet: String, run: String? = nil) {
        self.topic = topic
        self.message = message
        self.snippet = snippet
        self.run = run
    }
}

/// How far a chat was read, as `read` says it: its newest live message, and the newest row of one of the message log.
public struct ReadMark: Equatable, Sendable {
    public var upto: UInt64?
    public var n: UInt64?
    public var logChat: String?

    public var fields: [String: JSON] {
        var fields: [String: JSON] = [:]
        if let upto { fields["upto"] = .string(String(upto)) }
        if let n { fields["n"] = .number(Double(n)) }
        if let logChat { fields["log_chat"] = .string(logChat) }
        return fields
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
    /// When each chat was last active by its messages, as the engine reported it (`activity`).
    var active: [String: Int64] = [:]
    public internal(set) var rootRead: UInt64 = 0
    public var personalHub = false
    /// The server reads replies aloud with a voice service.
    public var narration = false
    /// Why the voice service is off right now (its computer is away), if so.
    public var narrationAway: String?
    /// The server rewrites replies for listening, so it wants them whole.
    public var narrationRewrite = false
    /// Vendetta can transcribe voice, which spoken mark notes need.
    public var transcription = false
    /// Why transcription is off right now (its computer is away), if so.
    public var transcriptionAway: String?
    /// The most voice one send carries, in seconds, as the server last said;
    /// nil until it has.
    public var voiceMaxSeconds: Int?
    public var device: String?
    /// Messages queued per agent chat for after the agent's turn, as the log of its computer has them.
    public internal(set) var queues: [String: MessageQueue] = [:]
    /// The owner's messages no server confirmed whose chat this one doesn't list, oldest first: no chat shows them.
    public internal(set) var unplaced: [Unplaced] = []
    /// Each chat's Progress, by topic, while its agent has a plan.
    public internal(set) var progress: [String: WireProgress] = [:]
    /// Every project file, as the server last listed or pushed them; asked
    /// for again on each connection, so never saved.
    public var projectFiles = ProjectFiles()
    /// This device's person is the admin, whose devices manage people.
    public var admin = false
    /// `agents` `restart` takes `headless` (`true` without a terminal, `false` in one).
    public var restartHeadless = false
    /// `agents` `restart` takes `login`.
    public var restartLogin = false
    /// Chats of several agents can be made.
    public var groupChats = false
    /// How many messages' copies asked for with `get_message` are still on their way.
    public internal(set) var awaitingCopies = 0
    /// The chat list in the server's order (docs/app-protocol.md, Chat list).
    public var list = KitChatList.empty
    /// The owner's pinned agents and projects, the same on every device.
    public var pins = Pins()

    /// The engine this copy reads; shared by copies until one changes.
    var engine = EngineBox()

    public init() {}

    /// The managers with anyone at work beneath them, at any depth.
    public var teamsAtWork: Set<String> {
        var found: Set<String> = []
        for topic in topics.values where topic.state.working {
            // Managers can manage each other: a chat isn't in its own team.
            var seen: Set<String> = [topic.id]
            var above = topic.managers
            while let id = above.popLast() {
                if seen.insert(id).inserted { above += topics[id]?.managers ?? [] }
            }
            found.formUnion(seen.subtracting([topic.id]))
        }
        return found
    }

    public static func == (a: ChatState, b: ChatState) -> Bool {
        a.epoch == b.epoch && a.seq == b.seq && a.groups == b.groups && a.topics == b.topics && a.messages == b.messages
            && a.rootRead == b.rootRead && a.personalHub == b.personalHub && a.narration == b.narration
            && a.narrationAway == b.narrationAway && a.narrationRewrite == b.narrationRewrite
            && a.transcription == b.transcription && a.transcriptionAway == b.transcriptionAway
            && a.voiceMaxSeconds == b.voiceMaxSeconds && a.device == b.device && a.queues == b.queues
            && a.progress == b.progress
            && a.unplaced == b.unplaced && a.projectFiles == b.projectFiles && a.admin == b.admin
            && a.restartHeadless == b.restartHeadless && a.restartLogin == b.restartLogin && a.groupChats == b.groupChats
            && a.awaitingCopies == b.awaitingCopies && a.list == b.list && a.pins == b.pins
    }

    /// A message of the owner's whose chat the server doesn't list, with that chat's title.
    public struct Unplaced: Equatable, Sendable, Identifiable {
        public var chat: String
        public var message: Message
        public var id: String { message.id }
    }

    public static func key(_ topic: String?) -> String { topic ?? rootKey }

    /// What a reply to a message names: the row of the message log it became, else its ID, which is
    /// only its own server's.
    public func replied(_ topic: String?, _ id: String) -> String { engine.engine.replied(topic: topic, id: id) }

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

    /// As `failUnconfirmed`, but for the sends `keep` names, which are still on their way to this connection.
    public mutating func failingUnconfirmed(except keep: [String] = []) -> (clients: [String], changes: Changes) {
        let failed = own().failUnconfirmed(keep: keep)
        return (failed.clients, take(failed.report))
    }

    /// Notes that a send is written to the server, the only one that knows its ID.
    @discardableResult
    public mutating func wentTo(clientId: String) -> Changes {
        take(own().wentTo(clientId: clientId, nowMs: Self.nowMs))
    }

    /// Keeps the `send` of a message just put in its chat, but for its attachments, until it is seen to have arrived:
    /// it goes at each connection, and with its server away it waits.
    @discardableResult
    public mutating func keepSend(clientId: String, frame: JSON) -> Changes {
        take(own().keepSend(clientId: clientId, frame: frame.serialized()))
    }

    /// Whether this device still keeps a message, to send again at each connection: it is not seen to have arrived.
    public func keeps(clientId: String) -> Bool { engine.engine.keeps(clientId: clientId) }

    /// How long ago a message was first written, for its `send`'s `ago_ms`; none for one that goes for the first time.
    public func ago(clientId: String) -> Int64? { engine.engine.ago(clientId: clientId, nowMs: Self.nowMs) }

    /// Whether Send again sends a message as a new one: its row says that it may have arrived, so under its own ID
    /// it runs no more.
    public func goesAnew(clientId: String) -> Bool { engine.engine.goesAnew(clientId: clientId) }

    /// The owner sends a failed message again, as it first went, as `newId` where it `goesAnew`; it stays failed when
    /// too little of it is kept.
    @discardableResult
    public mutating func again(clientId: String, as newId: String) -> Changes {
        take(own().again(clientId: clientId, newId: newId, nowMs: Self.nowMs))
    }

    private static var nowMs: Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    /// Has a message wait for its server; one already written goes again at the next connection.
    @discardableResult
    public mutating func hold(clientId: String) -> Changes { take(own().hold(clientId: clientId)) }

    /// Has a message just written wait behind earlier ones of its chat that wait.
    @discardableResult
    public mutating func holdBehind(clientId: String) -> Changes { take(own().holdBehind(clientId: clientId)) }

    /// Has a waiting message say it waits for an earlier one, as the server answers.
    @discardableResult
    public mutating func holdNext(clientId: String) -> Changes { take(own().holdNext(clientId: clientId)) }

    /// A message goes now; it fails, not confirmed, when its server may no longer know it and would run it twice.
    @discardableResult
    public mutating func go(clientId: String) -> Changes { take(own().go(clientId: clientId, nowMs: Self.nowMs)) }

    /// The messages to write at this connection, in the order written; one whose chat the server doesn't list is not
    /// among them.
    public var held: [KitHeld] { engine.engine.held() }

    /// Whether a message waits on this device for its server, in a chat listed or not.
    public func isHeld(clientId: String) -> Bool { engine.engine.isHeld(clientId: clientId) }

    /// Puts one of `unplaced` in the chat the owner picked, where it waits as it did, as the new message `newId`.
    @discardableResult
    public mutating func place(clientId: String, in topic: String, as newId: String) -> Changes {
        take(own().place(clientId: clientId, topic: topic, newId: newId))
    }

    /// Fails a send that did not leave this device; one that went before,
    /// unanswered, stays not confirmed.
    @discardableResult
    public mutating func failLocal(clientId: String, why: String) -> Changes {
        take(own().failLocal(clientId: clientId, why: why))
    }

    /// Whether Send again may run it twice: another server had it, and never confirmed it.
    public func mayRunTwice(clientId: String) -> Bool {
        engine.engine.mayRunTwice(clientId: clientId)
    }

    /// Whether another server was sent it, and may have it.
    public func wentElsewhere(clientId: String) -> Bool {
        engine.engine.wentElsewhere(clientId: clientId)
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

    /// Removes a failed message, as the owner discarded it or it goes again under its ID.
    @discardableResult
    public mutating func discard(clientId: String) -> Changes {
        take(own().discard(clientId: clientId))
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

    /// Marks a chat read, and says how far, if that is further than before. `all`: one of the message log also past
    /// what is drawn of it here.
    @discardableResult
    public mutating func markAllRead(_ topic: String?, all: Bool = false) -> (mark: ReadMark?, changes: Changes) {
        let marked = own().markAllRead(topic: topic, all: all)
        let mark = ReadMark(upto: marked.upto, n: marked.n, logChat: marked.logChat)
        return (mark.upto == nil && mark.n == nil ? nil : mark, take(marked.report))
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
    public func unreadUpto(_ topic: String?) -> UInt64? { engine.engine.unreadUpto(topic: topic) }

    /// Whether Mark as read would mark the chat.
    public func isMarkable(_ topic: String?) -> Bool {
        if let topic, topics[topic]?.log != nil { return !markable(among: [topic]).isEmpty }
        return unreadUpto(topic) != nil
    }

    /// The agent's live messages past the read marker, as the engine counts them.
    public func unread(_ topic: String?) -> Int { Int(engine.engine.unread(topic: topic)) }

    /// Every chat's unread count, those with any, in one call.
    public func unreadCounts() -> [String: Int] {
        Dictionary(engine.engine.unreadCounts().map { ($0.topic, Int($0.count)) }, uniquingKeysWith: { a, _ in a })
    }

    /// Unread across the chats that notify, as the app icon counts them:
    /// agent chats and Master, without muted ones; the root command chat is
    /// not shown.
    public var totalUnread: Int { Int(engine.engine.totalUnread()) }

    /// The chats Mark as read would mark: of `among`, or every chat.
    public func markable(among: [String]? = nil) -> [String] { engine.engine.markable(among: among) }

    public func latest(_ topic: String?) -> Message? {
        messages[Self.key(topic)]?.last
    }

    /// When a chat was last active, as the kit says it: a manager's folded routine updates
    /// leave it as it was. When it was made, while it holds no messages.
    public func activity(_ topic: Topic) -> Int64 { active[topic.id] ?? topic.createdMs }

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

    /// The chats by project, in the server's order (`list`), as
    /// `Tree.init(list:)` derives a view of it.
    public func tree(filter: String = "", exited: Bool = true, starting: Set<String> = [], project: String? = nil) -> Tree {
        Tree(
            list: list, topics: topics, groups: groups, unread: unreadCounts(),
            filter: filter, exited: exited, starting: starting, project: project)
    }

    /// The chats Mark as read covers, each once, over the list's nesting, as
    /// the shared kit says: each of `chats` itself, then every row beneath
    /// each of its rows, and every row of each of `projects`' sections, by title.
    public func readCovers(chats: [String] = [], projects: [String] = []) -> [String] {
        let sections = list.sections.filter { projects.contains(Tree.title($0, groups: groups)) }.map(\.id)
        return listReadCovers(list: list, chats: chats, projects: sections).filter { topics[$0] != nil }
    }

    /// What Mark all as read covers, each once: the Master, then every row
    /// in the list's order, then any chat in no row.
    public func readAll() -> [String] {
        listReadAll(list: list, everyone: topics.keys.sorted()).filter { topics[$0] != nil }
    }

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
    /// The server's list as a list shows it, never reordered
    /// (docs/app-protocol.md, Chat list), as the shared kit's `listView`
    /// decides it: without `exited`, exited chats hide unless they start
    /// again or hold `unread` messages in a chat that is not muted, as do
    /// rows of chats this device does not hold; with `filter`, what search
    /// keeps, on home by title, place, or project, on `project`'s page, its
    /// section alone, by title; with `once`, each chat once across the list
    /// (`dropEmpty`: a section it empties goes). Chats in `starting` the
    /// server still lists as exited show as starting.
    init(
        list: KitChatList, topics: [String: Topic], groups: [String: ProjectGroup], unread: [String: Int] = [:],
        filter: String, exited: Bool, starting: Set<String>, project: String?, once: Bool = false, dropEmpty: Bool = false
    ) {
        func shown(_ id: String) -> Topic? {
            guard var topic = topics[id] else { return nil }
            if topic.state == .exited, starting.contains(id) { topic.state = .starting }
            return topic
        }
        let chats = topics.values.map {
            KitViewChat(
                topic: $0.id, title: $0.title, place: $0.place ?? "", project: Tree.projectName($0, groups: groups), group: $0.group,
                exited: $0.state == .exited, starting: starting.contains($0.id) || $0.start != nil, muted: $0.muted,
                unread: UInt32(unread[$0.id] ?? 0))
        }
        let sections = project.map { name in list.sections.filter { Tree.title($0, groups: groups) == name }.map(\.id) }
        let options = KitViewOptions(
            query: filter.trimmingCharacters(in: .whitespaces), exited: exited, sections: sections, once: once, dropEmpty: dropEmpty)
        let view = listView(list: list, chats: chats, options: options)
        self.init(
            master: view.master.flatMap(shown),
            sections: TreeSection.withTeams(
                view.sections.map {
                    TreeSection(
                        id: $0.id, title: groups[$0.id]?.title ?? $0.title, name: groups[$0.id]?.name,
                        rows: TreeSection.nested($0.rows, topic: shown))
                }))
    }

    /// The project a chat runs in, as its section is titled.
    static func projectName(_ topic: Topic, groups: [String: ProjectGroup]) -> String {
        topic.group.flatMap { groups[$0]?.title } ?? "Other"
    }

    /// A section's title: a project shared with this person names its sharer.
    static func title(_ section: KitListSection, groups: [String: ProjectGroup]) -> String {
        groups[section.id]?.title ?? section.title
    }

    /// How many levels of teams a list nests; deeper members show at the last.
    public static let deepest = 8
}

extension TreeSection {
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
                found.append(TreeRow(topic: topic, team: level(depth + 1), managedBy: managedBy, elsewhere: row.elsewhere, band: row.band))
            }
            return found
        }
        return level(rows.first?.depth ?? 0)
    }

    /// Every row in order with how deep it is and its marks.
    var flat: [(topic: Topic, depth: Int, managedBy: String?, elsewhere: Bool, band: KitBand?)] {
        Self.flat(rows)
    }

    static func flat(_ rows: [TreeRow], depth: Int = 0) -> [(topic: Topic, depth: Int, managedBy: String?, elsewhere: Bool, band: KitBand?)] {
        rows.flatMap { [($0.topic, depth, $0.managedBy, $0.elsewhere, $0.band)] + flat($0.team, depth: depth + 1) }
    }

    /// The chats a manual reorder may move `lines[at]` among, in order, itself included: its
    /// level's rows beneath the same manager, in its group (the kit's `listSiblings`). A
    /// manager's own members are never among them.
    public static func siblings(_ lines: [TeamLine], at: Int) -> [String] {
        let kit = lines.map { KitSiblingRow(depth: UInt32($0.depth), band: $0.row.band) }
        return listSiblings(rows: kit, at: UInt32(at)).map { lines[Int($0)].row.id }
    }

    /// Its rows as the kit reads them, with their topics and, by the same
    /// index, each row's `managedBy`.
    var kit: (rows: [KitTreeRow], topics: [Topic], managers: [String?]) {
        let flat = flat
        return (
            flat.enumerated().map {
                KitTreeRow(topic: UInt32($0.offset), depth: UInt32($0.element.depth), elsewhere: $0.element.elsewhere, band: $0.element.band)
            },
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
    /// The message being handed to the agent, which `items` no longer has.
    public var sending: String?
    /// It waits until the owner resumes it.
    public var paused: Bool
}

extension ChatState {
    /// Every secret card's words asked again, as the harnesses they name
    /// changed: the chats holding one changed.
    public mutating func rewordSecrets() -> Changes {
        var changes = Changes()
        for (key, list) in messages where list.contains(where: { $0.secret != nil }) {
            messages[key] = list.map { var message = $0; message.rewordSecret(); return message }
            changes.chats.insert(key)
        }
        return changes
    }
}
