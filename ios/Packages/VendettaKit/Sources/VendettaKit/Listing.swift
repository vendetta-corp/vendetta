import Foundation

/// What the chat lists show of the state: the chats, their projects, and how
/// recently each was active, without the messages or the tool calls a working
/// agent changes all the time. It changes far less often than the state, so a
/// list drawn from it redraws only when the list would look different.
public struct Listing: Equatable, Sendable {
    /// The chats, without their tool calls.
    public private(set) var topics: [String: Topic] = [:]
    public private(set) var groups: [String: ProjectGroup] = [:]
    /// The groups any chat is in, the Master's included.
    public var chatGroups: Set<String> { Set(topics.values.compactMap(\.group)) }
    /// Each chat's newest message time, or when it was created.
    private(set) var activity: [String: Int64] = [:]
    /// The exited agents' chats with unread messages the badge counts: listed
    /// with exited agents hidden until they are read, so a finished task's
    /// reply waits there.
    public private(set) var unreadExited: Set<String> = []
    public private(set) var personalHub = false
    /// The server transcribes voice, so the lists offer voice notes.
    public private(set) var transcription = false
    /// This device's person is the admin, so the home menu offers Sharing.
    public private(set) var admin = false
    /// The trees this listing made: a listing never changes, and one redraw
    /// of the home screen asks for the same tree several times.
    private let trees = Trees()

    public init() {}

    public static func == (a: Listing, b: Listing) -> Bool {
        a.topics == b.topics && a.groups == b.groups && a.activity == b.activity
            && a.unreadExited == b.unreadExited && a.personalHub == b.personalHub
            && a.transcription == b.transcription && a.admin == b.admin
    }

    public init(_ state: ChatState) {
        topics = state.topics.mapValues(Self.listed)
        groups = state.groups
        activity = state.topics.mapValues(state.activity)
        unreadExited = Set(
            state.topics.values.filter { $0.state == .exited && !$0.muted && state.unread($0.id) > 0 }.map(\.id))
        personalHub = state.personalHub
        transcription = state.transcription
        admin = state.admin
    }

    /// A chat as the lists hold it: without what a working agent changes all the time.
    static func listed(_ topic: Topic) -> Topic {
        var listed = topic
        listed.tools = []
        listed.subagents = []
        return listed
    }

    /// Whether `state`'s chats `ids` are as this listing holds them, once
    /// their tool calls and subagents are left out: a change to those alone,
    /// as each tool a working agent starts is, leaves the listing as it is.
    public func holds(_ ids: Set<String>, of state: ChatState) -> Bool {
        ids.allSatisfy { id in
            guard let topic = state.topics[id], let held = topics[id] else { return false }
            return Self.listed(topic) == held
        }
    }

    /// The chats by project, as `ChatState.tree` has them.
    public func tree(filter: String = "", exited: Bool = true, starting: Set<String> = [], project: String? = nil) -> Tree {
        trees.tree(for: Trees.Key(filter: filter, exited: exited, starting: starting, project: project)) {
            Tree(
                topics: topics, groups: groups, activity: { activity[$0.id] ?? $0.createdMs },
                unread: { unreadExited.contains($0.id) }, filter: filter, exited: exited, starting: starting,
                project: project)
        }
    }

    /// When a chat was last active, as the list orders it.
    public func lastActive(_ topic: Topic) -> Int64 {
        activity[topic.id] ?? topic.createdMs
    }

    /// The project a chat runs in, as its section is titled.
    public func projectName(_ topic: Topic) -> String {
        Tree.projectName(topic, groups: groups)
    }

    /// Whether a chat appeared, went, or changed state since `earlier`: a
    /// turn's start or end, a question, an exit. History orders and dates its
    /// conversations by that activity, and the app hears of it only through
    /// chat events, so a history held is read again.
    public func historyMoved(since earlier: Listing) -> Bool {
        topics.count != earlier.topics.count
            || topics.contains { id, topic in earlier.topics[id]?.state != topic.state }
    }

    public func displayName(_ topic: String?) -> String {
        topic.flatMap { topics[$0]?.title } ?? "Vendetta"
    }

    /// Whether `topic` is in `manager`'s team at any depth.
    public func under(_ topic: String, _ manager: String) -> Bool {
        Tree.under(topic, manager, topics: topics)
    }
}

/// A listing's trees by what each was asked with; a few at most, as a search
/// asks for a new one with each keystroke.
private final class Trees: @unchecked Sendable {
    struct Key: Hashable {
        var filter: String
        var exited: Bool
        var starting: Set<String>
        var project: String?
    }

    private let lock = NSLock()
    private var made: [Key: Tree] = [:]

    func tree(for key: Key, make: () -> Tree) -> Tree {
        if let tree = lock.withLock({ made[key] }) { return tree }
        let tree = make()
        lock.withLock {
            if made.count >= 16 { made.removeAll() }
            made[key] = tree
        }
        return tree
    }
}

/// One chat's part of the state, as a chat and its row show it.
public struct ChatSummary: Equatable, Sendable {
    /// The chat, with its tool calls; nil for the root chat or one that is gone.
    public var topic: Topic?
    /// The newest message, as the chat's row previews it.
    public var latest: Message?
    public var unread: Int
    /// The messages waiting in the chat's queue, as the server holds them.
    public var queue: MessageQueue?
    /// Queued messages a server restart dropped.
    public var dropped: [MessageQueue.Item]?

    /// Messages wait in the chat's queue, or a server restart dropped some.
    public var queued: Bool { queue != nil || dropped != nil }

    public init(_ state: ChatState, topic id: String?) {
        topic = id.flatMap { state.topics[$0] }
        latest = state.latest(id)
        unread = state.unread(id)
        queue = id.flatMap { state.queues[$0] }
        dropped = id.flatMap { state.droppedQueues[$0] }
    }
}

/// The managers whose teams this device shows folded under them, one chat
/// per line as it keeps them. Teams start unfolded.
public struct FoldedTeams: Equatable, Sendable {
    public private(set) var managers: Set<String>

    public init(_ raw: String = "") {
        managers = Set(raw.split(separator: "\n").map(String.init))
    }

    public var raw: String { managers.sorted().joined(separator: "\n") }

    public func contains(_ manager: String) -> Bool { managers.contains(manager) }

    public mutating func toggle(_ manager: String) {
        if managers.remove(manager) == nil { managers.insert(manager) }
    }
}

/// What a folded team keeps out of the list: how many members, and whether
/// any of them needs the owner, so nothing urgent disappears with them.
public struct HiddenTeam: Equatable, Sendable {
    public var count: Int
    /// Hidden members with a question or an approval waiting.
    public var waiting: Int
    /// The most urgent of their states: an approval before a question.
    public var attention: AgentState?
}

/// One chat as a list draws it: how deep beneath a top-level chat it is,
/// and its row, whose team control folds what is beneath it.
public struct TeamLine: Equatable, Sendable, Identifiable {
    public var row: TreeRow
    /// 0 for a chat at the top, 1 for a member beneath its manager, and so on.
    public var depth: Int
    /// The chats it is drawn beneath, the top first: a member of several
    /// managers is listed beneath each, once on each path.
    public var ancestors: [String]
    public var topic: Topic { row.topic }
    /// The manager it is drawn beneath, nil at the top.
    public var parent: String? { ancestors.last }
    public var id: String { (ancestors + [row.id]).joined(separator: "/") }
}

extension TreeRow {
    /// The chat and everyone a list shows beneath it, in order: nothing
    /// beneath a folded manager, at any depth, unless the list is searching,
    /// which shows every match.
    public func lines(folded: FoldedTeams, searching: Bool, depth: Int = 0, ancestors: [String] = []) -> [TeamLine] {
        let open = searching || !folded.contains(id)
        return [TeamLine(row: self, depth: depth, ancestors: ancestors)]
            + (open ? team.flatMap { $0.lines(folded: folded, searching: searching, depth: depth + 1, ancestors: ancestors + [id]) } : [])
    }

    /// What folding keeps out of the list, or nil when it hides nothing:
    /// everyone beneath, at any depth.
    public func hidden(folded: Bool, searching: Bool) -> HiddenTeam? {
        guard folded, !searching, !team.isEmpty else { return nil }
        let waiting = members.map(\.state).filter(\.needsAttention)
        return HiddenTeam(
            count: members.count, waiting: waiting.count, attention: waiting.min { ChatState.priority($0) < ChatState.priority($1) })
    }
}
