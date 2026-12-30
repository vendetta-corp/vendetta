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
    /// When each chat was last active (`ChatState.activity`).
    private(set) var activity: [String: Int64] = [:]
    /// The exited agents' chats with unread messages: the kit's view lists
    /// one with exited agents hidden until it is read, so a finished task's
    /// reply waits there.
    public private(set) var unreadExited: Set<String> = []
    public private(set) var personalHub = false
    /// The server transcribes voice, so the lists offer voice notes.
    public private(set) var transcription = false
    /// Why transcription is off right now (its computer is away), if so.
    public private(set) var transcriptionAway: String?
    /// This device's person is the admin, so the home menu offers Sharing.
    public private(set) var admin = false
    /// `agents` `restart` takes `headless` (`true` without a terminal, `false` in one).
    public private(set) var restartHeadless = false
    /// `agents` `restart` takes `login`.
    public private(set) var restartLogin = false
    /// The chat list in the server's order; while this device's reorder is
    /// out, as it moved it (`AppModel.reorderAgents`).
    public private(set) var list = KitChatList.empty
    /// The owner's pinned agents and projects.
    public private(set) var pins = Pins()
    /// The words of each member tag its chats can show, beneath no manager
    /// or one of theirs: asked of the kit once for this listing, as it is
    /// shown (`warm`), never for one only compared and dropped.
    public var tags: [TeamTag: TeamTag.Words] { words.tags(topics) }
    /// How each shared chat's header words its sharing, by chat, for chats
    /// shared with someone or by them: asked once, as `tags` are.
    public var sharing: [String: SharingWords] { words.sharing(topics) }
    /// The trees this listing made: a listing never changes, and one redraw
    /// of the home screen asks for the same tree several times.
    private let trees = Trees()
    private let words = Worded()
    private let mentionOrders = MentionOrders()

    public init() {}

    public static func == (a: Listing, b: Listing) -> Bool {
        a.topics == b.topics && a.groups == b.groups && a.activity == b.activity
            && a.unreadExited == b.unreadExited && a.personalHub == b.personalHub
            && a.transcription == b.transcription && a.transcriptionAway == b.transcriptionAway && a.admin == b.admin && a.restartHeadless == b.restartHeadless && a.restartLogin == b.restartLogin && a.list == b.list && a.pins == b.pins
    }

    /// A listing told from the next one shown at once, where `==` compares every chat: equal only to itself.
    public struct Shown: Equatable, Sendable {
        public let listing: Listing

        public static func == (a: Shown, b: Shown) -> Bool { a.listing.words === b.listing.words }
    }

    public var shown: Shown { Shown(listing: self) }

    /// Whether this listing differs from `other` only in when chats were last active,
    /// as with every new message: the lists' order of history moves, nothing else.
    public func differsOnlyInActivity(from other: Listing) -> Bool {
        activity != other.activity && topics == other.topics && groups == other.groups
            && unreadExited == other.unreadExited && personalHub == other.personalHub
            && transcription == other.transcription && transcriptionAway == other.transcriptionAway && admin == other.admin && restartHeadless == other.restartHeadless && restartLogin == other.restartLogin && list == other.list && pins == other.pins
    }

    public init(_ state: ChatState, list held: KitChatList? = nil) {
        topics = state.topics.mapValues(Self.listed)
        groups = state.groups
        activity = state.topics.mapValues(state.activity)
        // Asked of the exited chats alone: a listing is made for every topic event. A muted one
        // stays hidden whatever it holds (the kit's `list_view`), so it is not asked about.
        unreadExited = Set(state.topics.values.filter { $0.state == .exited && !$0.muted && state.unread($0.id) > 0 }.map(\.id))
        personalHub = state.personalHub
        transcription = state.transcription
        transcriptionAway = state.transcriptionAway
        admin = state.admin
        restartHeadless = state.restartHeadless
        restartLogin = state.restartLogin
        list = held ?? state.list
        pins = state.pins
    }

    /// What views ask of all its chats at once.
    public var roll: Roll { words.roll(topics, groups) }

    /// Works out what rows and screens read of this listing, its tags' and sharing's
    /// words and its roll, before they draw: the model calls it once a listing is shown.
    public func warm() {
        _ = tags
        _ = sharing
        _ = roll
    }

    static func tagWords(_ topics: [String: Topic]) -> [TeamTag: TeamTag.Words] {
        var words: [TeamTag: TeamTag.Words] = [:]
        for topic in topics.values where !topic.master && !topic.managers.isEmpty {
            for under in [nil] + topic.managers.map(Optional.some) {
                if let tag = TeamTag.of(topic, in: topics, under: under), words[tag] == nil { words[tag] = tag.words }
            }
        }
        return words
    }

    /// A member tag's words, as the listing worked them out.
    public func words(_ tag: TeamTag) -> TeamTag.Words {
        tags[tag] ?? tag.words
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

    /// The chats by project, in the server's order, as `ChatState.tree` has them.
    public func tree(
        filter: String = "", exited: Bool = true, starting: Set<String> = [], project: String? = nil, once: Bool = false,
        dropEmpty: Bool = false
    ) -> Tree {
        let key = Trees.Key(filter: filter, exited: exited, starting: starting, project: project, once: once, dropEmpty: dropEmpty)
        return trees.tree(for: key) {
            Tree(
                list: list, topics: topics, groups: groups, unread: Dictionary(uniqueKeysWithValues: unreadExited.map { ($0, 1) }), filter: filter, exited: exited,
                starting: starting, project: project, once: once, dropEmpty: dropEmpty)
        }
    }

    /// The agents @ lists in a chat, by topic, each once: its project's
    /// first, as that project's page lists them, then the Master and the rest
    /// in the list's order (the kit's `mentionAgents`). Asked once for each
    /// project, however often the owner types.
    public func mentionOrder(in chat: String?) -> [String] {
        let group = chat.flatMap { topics[$0]?.group }
        let key = MentionOrders.Key(group: group, master: chat != nil && chat == list.master)
        return mentionOrders.order(for: key) {
            mentionAgents(list: list, topic: chat, group: group).filter { topics[$0] != nil }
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

/// What views ask of all of a listing's chats at once, from one pass over them.
public struct Roll: Equatable, Sendable {
    /// Who works directly for each manager.
    public private(set) var members: [String: [String]] = [:]
    /// How many agents run in each project, by its title.
    public private(set) var live: [String: Int] = [:]
    /// The projects with an agent, by title.
    public private(set) var projects: [String] = []
    /// The owner's own projects, by name.
    public private(set) var own: [String] = []
    /// Each group by its project's title.
    public private(set) var groups: [String: ProjectGroup] = [:]
    /// Whom chats of each project are shared with, each once, by its title.
    public private(set) var shares: [String: [WireShareTo]] = [:]

    init() {}

    init(_ topics: [String: Topic], _ groups: [String: ProjectGroup]) {
        var used: Set<String> = []
        var shared: [String: [String: WireShareTo]] = [:]
        for topic in topics.values {
            for id in topic.managers { members[id, default: []].append(topic.id) }
            let project = Tree.projectName(topic, groups: groups)
            for share in topic.shares { shared[project, default: [:]][share.id] = share }
            guard !topic.master else { continue }
            used.insert(project)
            if topic.state != .exited { live[project, default: 0] += 1 }
        }
        projects = used.sorted()
        shares = shared.mapValues { $0.values.sorted { ($0.name, $0.id) < ($1.name, $1.id) } }
        own = groups.values.filter { $0.sharedBy == nil }.map(\.name).sorted()
        for group in groups.values { self.groups[group.title] = group }
    }

    /// Everyone in the teams of `managers`, at any depth.
    public func beneath(_ managers: some Sequence<String>) -> Set<String> {
        var found: Set<String> = []
        var next = managers.flatMap { members[$0] ?? [] }
        while let id = next.popLast() {
            if found.insert(id).inserted { next += members[id] ?? [] }
        }
        return found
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
        var once: Bool
        var dropEmpty: Bool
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

/// A listing's @ orders by the open chat's project, worked out on first asking.
private final class MentionOrders: @unchecked Sendable {
    struct Key: Hashable {
        var group: String?
        /// The Master's chat puts no project first.
        var master: Bool
    }

    private let lock = NSLock()
    private var made: [Key: [String]] = [:]

    func order(for key: Key, make: () -> [String]) -> [String] {
        lock.withLock {
            if let order = made[key] { return order }
            let order = make()
            made[key] = order
            return order
        }
    }
}

/// A listing's tag and sharing words and its roll, worked out on first asking: a listing is
/// made and compared for every change, and kept only when it differs.
private final class Worded: @unchecked Sendable {
    private let lock = NSLock()
    private var tagWords: [TeamTag: TeamTag.Words]?
    private var sharingWords: [String: SharingWords]?
    private var rolled: Roll?

    func roll(_ topics: [String: Topic], _ groups: [String: ProjectGroup]) -> Roll {
        lock.withLock {
            if let rolled { return rolled }
            let roll = Roll(topics, groups)
            rolled = roll
            return roll
        }
    }

    func tags(_ topics: [String: Topic]) -> [TeamTag: TeamTag.Words] {
        lock.withLock {
            if let tagWords { return tagWords }
            let words = Listing.tagWords(topics)
            tagWords = words
            return words
        }
    }

    func sharing(_ topics: [String: Topic]) -> [String: SharingWords] {
        lock.withLock {
            if let sharingWords { return sharingWords }
            var words: [String: SharingWords] = [:]
            for topic in topics.values where topic.shared != nil || !topic.shares.isEmpty {
                words[topic.id] = SharingWords.of(topic)
            }
            sharingWords = words
            return words
        }
    }
}

/// One chat's part of the state, as a chat and its row show it.
public struct ChatSummary: Equatable, Sendable {
    /// The chat, with its tool calls; nil for the root chat or one that is gone.
    public var topic: Topic?
    /// The newest message, as the chat's row previews it.
    public var latest: Message?
    /// When it was last active (`ChatState.activity`).
    public var active: Int64?
    public var unread: Int
    /// The messages waiting in the chat's queue, as the server holds them.
    public var queue: MessageQueue?

    /// Messages wait in the chat's queue.
    public var queued: Bool { queue != nil }

    public init(_ state: ChatState, topic id: String?) {
        topic = id.flatMap { state.topics[$0] }
        latest = state.latest(id)
        active = topic.map(state.activity)
        unread = state.unread(id)
        queue = id.flatMap { state.queues[$0] }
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

    /// The folds a list draws with: a search opens every team, as it shows every match, and a `dragged`
    /// manager's folds until the drop.
    public func shown(searching query: String = "", dragged: String? = nil) -> FoldedTeams {
        guard query.trimmingCharacters(in: .whitespaces).isEmpty else { return FoldedTeams() }
        var folds = self
        if let dragged { folds.managers.insert(dragged) }
        return folds
    }

    public mutating func toggle(_ manager: String) {
        if managers.remove(manager) == nil { managers.insert(manager) }
    }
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
    /// beneath a folded manager, at any depth.
    public func lines(folded: FoldedTeams, depth: Int = 0, ancestors: [String] = []) -> [TeamLine] {
        [TeamLine(row: self, depth: depth, ancestors: ancestors)]
            + (folded.contains(id) ? [] : team.flatMap { $0.lines(folded: folded, depth: depth + 1, ancestors: ancestors + [id]) })
    }
}

/// A shared chat's sharing, as its header words it.
public struct SharingWords: Equatable, Sendable {
    /// "Shared with Ana and Ben", for a chat the owner shares.
    public var with: String?
    /// Why the person who shared it can't be reached now, for one shared with the owner.
    public var note: String?
    /// What VoiceOver reads of who shared it.
    public var spoken: String?

    /// A chat's sharing words, asked of the kit once for each sharer and
    /// state and each list of names: a listing is made for every topic event.
    static func of(_ topic: Topic) -> SharingWords {
        let key = Key(by: topic.shared?.by, linked: topic.shared?.state == .linked, names: topic.shares.map(\.name))
        if let words = lock.withLock({ said[key] }) { return words }
        let words = SharingWords(
            with: sharedWith(topic.shares), note: topic.shared?.stateNote, spoken: topic.shared?.accessibilityLabel)
        lock.withLock {
            // Sharing comes and goes: start over well before it grows.
            if said.count > 2_000 { said.removeAll() }
            said[key] = words
        }
        return words
    }

    private struct Key: Hashable {
        var by: String?
        var linked: Bool
        var names: [String]
    }
    nonisolated(unsafe) private static var said: [Key: SharingWords] = [:]
    private static let lock = NSLock()
}
