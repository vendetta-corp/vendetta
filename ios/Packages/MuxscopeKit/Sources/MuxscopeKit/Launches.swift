import Foundation

/// Agents and managers started from this device, until their chats appear,
/// and the chat to open when one does: a new chat in the launch's project,
/// unless the owner opened another chat since starting it.
public struct Launches: Equatable, Sendable {
    public struct Launch: Equatable, Sendable, Identifiable {
        public let id: UUID
        public var project: String
        public var provider: String?
        public var since: Date
        public var manager: Bool
        /// Every chat there was when it started: none of them is its own.
        public var known: Set<String>
        /// How many chats the owner had opened when it started.
        public var opens: Int
        /// Listed as starting: the worker took the request, or a manager's is on its way.
        public var shown: Bool
        /// Its chat, once it appeared.
        public var chat: String?
    }

    /// A chat as launches match it.
    public struct Chat: Equatable, Sendable {
        public var id: String
        public var project: String
        public var created: Date
        public var manager: Bool

        public init(id: String, project: String, created: Date, manager: Bool) {
            self.id = id
            self.project = project
            self.created = created
            self.manager = manager
        }
    }

    /// A launch's chat is made after it starts; this much earlier still
    /// counts, for the server's clock against the phone's.
    public static let skew: TimeInterval = 30

    public private(set) var all: [Launch] = []

    public init() {}

    public var isEmpty: Bool { all.isEmpty }

    /// Starts tracking a launch, given every chat there is now and how many
    /// chats the owner has opened so far.
    @discardableResult
    public mutating func start(
        project: String, provider: String?, manager: Bool, at since: Date = Date(), chats: some Sequence<String>,
        opens: Int, shown: Bool
    ) -> UUID {
        let launch = Launch(
            id: UUID(), project: project, provider: provider, since: since, manager: manager, known: Set(chats),
            opens: opens, shown: shown)
        all.append(launch)
        return launch.id
    }

    /// Lists it as starting.
    public mutating func show(_ id: UUID) {
        guard let index = all.firstIndex(where: { $0.id == id }) else { return }
        all[index].shown = true
    }

    public mutating func remove(_ id: UUID) {
        all.removeAll { $0.id == id }
    }

    /// Gives each new chat to the first launch still waiting in its project,
    /// a manager's chat to a manager's launch first; each chat goes to one
    /// launch. A new chat is one that was not there when the launch started,
    /// made after it started. Returns the chat to open: the first to arrive
    /// for a launch since which the owner opened no other chat.
    public mutating func arrive(_ chats: [Chat], opens: Int) -> String? {
        guard all.contains(where: { $0.chat == nil }) else { return nil }
        let claimed = Set(all.compactMap(\.chat))
        var open: String?
        for chat in chats.sorted(by: { ($0.created, $0.id) < ($1.created, $1.id) }) where !claimed.contains(chat.id) {
            let waits = { (launch: Launch) in
                launch.chat == nil && launch.project == chat.project && !launch.known.contains(chat.id)
                    && chat.created >= launch.since.addingTimeInterval(-Self.skew)
            }
            guard
                let index = all.firstIndex(where: { waits($0) && $0.manager == chat.manager })
                    ?? all.firstIndex(where: waits)
            else { continue }
            all[index].chat = chat.id
            if open == nil && all[index].opens == opens { open = chat.id }
        }
        return open
    }

    /// The launches listed as starting in a project whose chats have yet to appear.
    public func starting(in project: String) -> [Launch] {
        all.filter { $0.shown && $0.chat == nil && $0.project == project }
    }

    /// The launches listed as starting whose chats have yet to appear.
    public var waiting: [Launch] {
        all.filter { $0.shown && $0.chat == nil }
    }
}

extension ChatState {
    /// Every chat in a project, as launches match it.
    public var launchChats: [Launches.Chat] {
        topics.values.compactMap { topic in
            guard let project = topic.group.flatMap({ groups[$0]?.name }) else { return nil }
            return Launches.Chat(
                id: topic.id, project: project, created: Date(timeIntervalSince1970: TimeInterval(topic.createdMs) / 1000),
                manager: topic.manager)
        }
    }
}
