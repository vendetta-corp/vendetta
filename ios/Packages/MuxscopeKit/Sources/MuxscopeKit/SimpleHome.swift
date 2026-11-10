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

/// What a Simple project header says of a container project's machine: a
/// container mark always, and its state's word only when it is not running.
public struct SimpleMachineMark: Equatable, Sendable {
    /// Nil while it runs.
    public var word: String?

    public init(word: String?) { self.word = word }
}

/// Simple mode's home: one list of chats grouped by project.
public enum SimpleHome {
    /// An ended chat's second line in Simple mode: "Ended", then what it last said.
    public static func endedLine(preview: String?) -> String {
        let preview = preview?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return preview.isEmpty ? "Ended" : "Ended · \(preview)"
    }

    /// A project's machine mark: from its listed status (a container project
    /// with no chats yet), else its group's machine; nil for a project with none.
    public static func machineMark(status: ProjectStatus?, machine: WireAgentMachine?) -> SimpleMachineMark? {
        if let status { return SimpleMachineMark(word: status == .running ? nil : status.label) }
        if let machine { return SimpleMachineMark(word: machine.state == .running ? nil : machine.state.rawValue) }
        return nil
    }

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
