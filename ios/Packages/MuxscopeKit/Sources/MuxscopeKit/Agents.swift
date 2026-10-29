import Foundation

/// A conversation from Muxscope's activity history: live agents and exited
/// ones that can be resumed.
public struct HistoryEntry: Equatable, Sendable, Identifiable {
    /// A handle valid until the server lists history again.
    public var id: String
    public var title: String
    public var provider: String
    public var project: String
    public var state: AgentState
    public var exited: Bool
    public var updated: Date
    /// The app chat of this conversation, when it has one.
    public var topic: String?
    /// Muxscope's identity for the conversation, which notification links hash.
    public var conversationKey: String

    public init(wire: WireHistoryEntry) {
        id = wire.id
        title = wire.title
        provider = wire.provider
        project = wire.project
        state = AgentState(wire.state)
        exited = wire.state == .exited
        updated = Date(timeIntervalSince1970: TimeInterval(wire.updated_ms) / 1000)
        topic = wire.topic
        conversationKey = wire.conversation_key
    }

    /// History in the server's order: live first, running leading, then by activity.
    public static func list(_ value: JSON) -> [HistoryEntry] {
        ((try? value["entries"].decode([WireHistoryEntry].self)) ?? []).map(HistoryEntry.init(wire:))
    }

    public func matches(_ query: String) -> Bool {
        query.isEmpty || title.localizedCaseInsensitiveContains(query)
            || project.localizedCaseInsensitiveContains(query)
    }
}

/// What deleting an exited conversation deletes, for the owner to confirm,
/// and the plan to send back unchanged.
public struct HistoryDeletion: Equatable, Sendable, Identifiable {
    /// A topic or chat the deletion removes.
    public struct Place: Equatable, Sendable, Hashable {
        public var platform: String
        public var name: String

        /// As a confirmation names it, such as Telegram topic “Coach”.
        public var label: String {
            let kind =
                switch platform {
                case "telegram": "Telegram topic"
                case "discord": "Discord channel"
                case "app": "App chat"
                default: platform.capitalized
                }
            return "\(kind) “\(name)”"
        }
    }

    public var entry: HistoryEntry
    public var plan: String
    public var title: String
    public var places: [Place]
    public var id: String { entry.id }

    public init?(_ value: JSON, entry: HistoryEntry) {
        guard let plan = value["plan"].string, !plan.isEmpty else { return nil }
        self.entry = entry
        self.plan = plan
        title = value["title"].string.flatMap { $0.isEmpty ? nil : $0 } ?? entry.title
        places = (value["topics"].array ?? []).compactMap { topic in
            guard let platform = topic["platform"].string, let name = topic["name"].string else { return nil }
            return Place(platform: platform, name: name)
        }
    }
}

/// A project a new agent can start in: a real tmux session and its folder.
public struct ProjectSession: Equatable, Sendable, Identifiable, Hashable {
    public var name: String
    public var cwd: String
    public var id: String { name }

    public init(name: String, cwd: String) {
        self.name = name
        self.cwd = cwd
    }

    /// Projects as the server lists them: once each, by name.
    public static func list(_ value: JSON) -> [ProjectSession] {
        ((try? value["sessions"].decode([WireProject].self)) ?? []).map { ProjectSession(name: $0.name, cwd: $0.cwd) }
    }
}

/// What a search looks through.
public enum SearchScope: String, CaseIterable, Sendable {
    case all = "All", titles = "Titles", messages = "Messages"
}

/// Pinned projects and chats, in the owner's order.
public struct Pins: Codable, Equatable, Sendable {
    public var projects: [String] = []
    public var chats: [String] = []

    public init() {}

    public func pinned(project: String) -> Bool { projects.contains(project) }
    public func pinned(chat: String) -> Bool { chats.contains(chat) }

    public mutating func toggle(project: String) {
        if let index = projects.firstIndex(of: project) { projects.remove(at: index) } else { projects.append(project) }
    }

    public mutating func toggle(chat: String) {
        if let index = chats.firstIndex(of: chat) { chats.remove(at: index) } else { chats.append(chat) }
    }

    /// Pinned projects first in pin order, then the rest in their own order;
    /// inside each, pinned chats first in pin order.
    public func arrange(_ tree: Tree) -> Tree {
        func rank(_ id: String, in order: [String]) -> Int { order.firstIndex(of: id) ?? Int.max }
        var sections = tree.sections.map { section -> TreeSection in
            var section = section
            let pinned = section.topics.filter { chats.contains($0.id) }.sorted { rank($0.id, in: chats) < rank($1.id, in: chats) }
            section.topics = pinned + section.topics.filter { !chats.contains($0.id) }
            return section
        }
        let top = sections.filter { projects.contains($0.title) }.sorted { rank($0.title, in: projects) < rank($1.title, in: projects) }
        sections = top + sections.filter { !projects.contains($0.title) }
        return Tree(master: tree.master, sections: sections)
    }
}
