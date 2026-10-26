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

    public init?(json: JSON) {
        guard let id = json["id"].string else { return nil }
        self.id = id
        provider = json["provider"].string ?? ""
        project = json["project"].string ?? json["tmux_session"].string ?? ""
        let raw = json["title"].string ?? ""
        // Titles come from terminal titles: drop provider markers and glyphs.
        let clean = Topic(id: id, name: raw).title(in: nil)
        title = clean.isEmpty ? (provider.isEmpty ? "Agent" : provider.capitalized) : clean
        exited = json["exited"].bool ?? false
        state = exited ? .exited : AgentState(rawValue: json["state"].string ?? "") ?? .unknown
        updated = Date(timeIntervalSince1970: (json["updated_ms"].number ?? 0) / 1000)
        topic = json["topic"].string
        conversationKey = json["conversation_key"].string ?? ""
    }

    /// Live first, by activity like the TUI's history, then exited newest first.
    public static func list(_ value: JSON) -> [HistoryEntry] {
        let entries = (value["entries"].array ?? []).compactMap(HistoryEntry.init(json:))
        return entries.sorted { a, b in
            if a.exited != b.exited { return !a.exited }
            if !a.exited && (a.state == .running) != (b.state == .running) { return a.state == .running }
            return a.updated > b.updated
        }
    }

    public func matches(_ query: String) -> Bool {
        query.isEmpty || title.localizedCaseInsensitiveContains(query)
            || project.localizedCaseInsensitiveContains(query)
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

    public static func list(_ value: JSON) -> [ProjectSession] {
        var seen = Set<String>()
        return (value["sessions"].array ?? []).compactMap { session in
            guard let name = session["tmux_session_name"].string, let cwd = session["cwd"].string,
                !name.isEmpty, seen.insert(name).inserted
            else { return nil }
            return ProjectSession(name: name, cwd: cwd)
        }
        .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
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
