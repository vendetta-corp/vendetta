import Foundation

/// What the chat lists show of the state: the chats, their projects, and how
/// recently each was active, without the messages or the tool calls a working
/// agent changes all the time. It changes far less often than the state, so a
/// list drawn from it redraws only when the list would look different.
public struct Listing: Equatable, Sendable {
    /// The chats, without their tool calls.
    public private(set) var topics: [String: Topic] = [:]
    public private(set) var groups: [String: ProjectGroup] = [:]
    /// Each chat's newest message time, or when it was created.
    private(set) var activity: [String: Int64] = [:]
    public private(set) var personalHub = false

    public init() {}

    public init(_ state: ChatState) {
        topics = state.topics.mapValues { topic in
            var listed = topic
            listed.tools = []
            return listed
        }
        groups = state.groups
        activity = state.topics.mapValues(state.activity)
        personalHub = state.personalHub
    }

    /// The chats by project, as `ChatState.tree` has them.
    public func tree(filter: String = "", exited: Bool = true, starting: Set<String> = [], project: String? = nil) -> Tree {
        Tree(
            topics: topics, groups: groups, activity: { activity[$0.id] ?? $0.createdMs }, filter: filter,
            exited: exited, starting: starting, project: project)
    }

    /// The project a chat runs in, as its section is titled.
    public func projectName(_ topic: Topic) -> String {
        Tree.projectName(topic, groups: groups)
    }

    public func displayName(_ topic: String?) -> String {
        topic.flatMap { topics[$0]?.title } ?? "Muxscope"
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
