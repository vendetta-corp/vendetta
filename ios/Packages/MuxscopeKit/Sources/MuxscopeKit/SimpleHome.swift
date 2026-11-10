import Foundation

/// A project in Simple mode's home: its chats, flat (a team's members are
/// ordinary chats in their project), the live ones first in the list's
/// order, then the ended ones, newest first, greyed and resumed by a tap.
public struct SimpleSection: Equatable, Sendable, Identifiable {
    public var section: TreeSection
    public var live: [Topic]
    /// Newest first.
    public var ended: [Topic]
    public var id: String { section.id }
    public var title: String { section.title }

    public init(section: TreeSection, live: [Topic], ended: [Topic]) {
        self.section = section
        self.live = live
        self.ended = ended
    }

    /// The ended chats shown: the newest `limit` until the owner asks for more.
    public func shownEnded(expanded: Bool, limit: Int = SimpleHome.endedLimit) -> [Topic] {
        expanded ? ended : Array(ended.prefix(limit))
    }

    /// How many ended chats "Show N more" reveals.
    public func hiddenEnded(expanded: Bool, limit: Int = SimpleHome.endedLimit) -> Int {
        expanded ? 0 : max(0, ended.count - limit)
    }
}

/// Simple mode's home: one list of chats grouped by project.
public enum SimpleHome {
    /// Ended chats shown in a project before "Show N more".
    public static let endedLimit = 3

    /// Each of the tree's sections, flattened: no team nesting, ended chats
    /// after the live ones, newest first by `activity`. Projects with no chats
    /// (container projects, shared ones) stay, empty, as `withProjects` adds them.
    public static func sections(_ tree: Tree, activity: (Topic) -> Int64) -> [SimpleSection] {
        tree.sections.map { section in
            let chats = section.rows.flatMap { [$0.topic] + $0.members }
            var seen = Set<String>()
            let unique = chats.filter { seen.insert($0.id).inserted }
            let live = unique.filter { $0.state != .exited }
            let ended = unique.filter { $0.state == .exited }.sorted { activity($0) > activity($1) }
            return SimpleSection(section: section, live: live, ended: ended)
        }
    }
}
