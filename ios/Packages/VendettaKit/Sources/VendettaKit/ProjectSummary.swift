import Foundation

/// A project as the projects view lists it, like the terminal chooser's
/// project rows: its agents counted by state, each count before its state's
/// icon, only the states it has, then its exited conversations.
public struct ProjectSummary: Equatable, Sendable, Identifiable {
    public struct Count: Equatable, Sendable {
        public var state: AgentState
        public var count: Int
    }

    public var name: String
    /// Live agents by state, in `ProjectSummary.order`, only states it has.
    public var counts: [Count]
    /// Exited chats here, and exited conversations history lists here without one.
    public var exited: Int
    /// The project's chats, managers' members from other projects included.
    public var chats: [String]
    public var id: String { name }

    /// The order the counts go in: what needs the owner first.
    public static let order: [AgentState] = [.approval, .question, .running, .starting, .teamWorking, .idle, .unknown]

    /// The most urgent state an agent here waits on the owner in, if any.
    public var attention: AgentState? { counts.first { $0.state.needsAttention }?.state }

    /// The counts of what waits on the owner alone, for where the rest has no room.
    public var waiting: ProjectSummary {
        var summary = self
        summary.counts = counts.filter { $0.state.needsAttention }
        return summary
    }

    /// How many agents run here, exited ones left out.
    public var live: Int { counts.reduce(0) { $0 + $1.count } }

    /// What VoiceOver reads after the name.
    public var spoken: String {
        let parts = counts.map { "\($0.count) \($0.state.label.lowercased())" } + (exited > 0 ? ["\(exited) exited"] : [])
        return parts.isEmpty ? "No agents" : parts.joined(separator: ", ")
    }

    public init(name: String, counts: [Count], exited: Int, chats: [String]) {
        self.name = name
        self.counts = counts
        self.exited = exited
        self.chats = chats
    }

    /// One project's summary: `topics` are its chats (as its tree section has
    /// them), `history` every conversation history lists.
    public init(name: String, topics: [Topic], history: [HistoryEntry]) {
        var byState: [AgentState: Int] = [:]
        for topic in topics where topic.state != .exited { byState[topic.state, default: 0] += 1 }
        let chats = Set(topics.map(\.id))
        let ended = topics.filter { $0.state == .exited }.count
            + history.filter { $0.exited && $0.project == name && !($0.topic.map(chats.contains) ?? false) }.count
        self.init(
            name: name,
            counts: Self.order.compactMap { state in byState[state].map { Count(state: state, count: $0) } },
            exited: ended, chats: topics.map(\.id))
    }

    /// Every project, in the tree's order (pinned first, then most recent
    /// activity), then projects only history knows, newest first, then those
    /// only a vendetta.toml in `files` names, such as one waiting for trust;
    /// with a `query`, only those whose name holds it. `tree` should list exited
    /// chats, so they count. Each counts the chats `topics` gives for it, by
    /// default its tree section's; the projects view gives what entering the
    /// project shows, its members away from their manager included.
    /// `masterProject`, whose past conversations are the Master's, comes only
    /// from the tree.
    public static func list(
        tree: Tree, history: [HistoryEntry], query: String = "", topics: ((String) -> [Topic])? = nil,
        files: ProjectFiles = ProjectFiles(), masterProject: String? = nil
    ) -> [ProjectSummary] {
        var summaries = tree.sections.map {
            ProjectSummary(name: $0.title, topics: topics?($0.title) ?? $0.topics, history: history)
        }
        var known = Set(summaries.map(\.name))
        if let masterProject { known.insert(masterProject) }
        for entry in history.sorted(by: { $0.updated > $1.updated }) where entry.exited && !entry.project.isEmpty {
            guard known.insert(entry.project).inserted else { continue }
            summaries.append(ProjectSummary(name: entry.project, topics: [], history: history))
        }
        for file in files.files where known.insert(file.project).inserted {
            summaries.append(ProjectSummary(name: file.project, topics: [], history: history))
        }
        let needle = query.trimmingCharacters(in: .whitespaces).lowercased()
        guard !needle.isEmpty else { return summaries }
        return summaries.filter { $0.name.lowercased().contains(needle) }
    }
}

extension TreeSection {
    /// Whether `title` holds `query`, whatever the case, or there is none.
    public static func matches(_ title: String, _ query: String) -> Bool {
        treeTitleMatches(title: title, query: query)
    }

    /// The agents whose names hold `query`, as a project's screen searches
    /// them: a manager that matches keeps its team, one that does not shows
    /// with those of its members that do, at any depth.
    public func matching(_ query: String) -> TreeSection {
        guard !query.trimmingCharacters(in: .whitespaces).isEmpty else { return self }
        let (rows, topics, managers) = kit
        var section = self
        section.rows = Self.nested(treeMatching(rows: rows, titles: topics.map(\.title), query: query), topics: topics, managers: managers)
        return section
    }
}

/// Unread messages over several chats, as a project row, a team, or the app
/// badge counts them: a muted chat notifies no one, so it adds nothing. Its
/// own row still shows its own count.
public enum UnreadTotal {
    public static func of(_ chats: [(unread: Int, muted: Bool)]) -> Int {
        chats.reduce(0) { $0 + ($1.muted ? 0 : $1.unread) }
    }
}
