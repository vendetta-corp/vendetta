import Foundation

/// What Simple mode shows of a chat's state: working, or needing the
/// person, or nothing. Whether its agent is still running or has exited is
/// not the person's concern: idle and exited look the same.
public enum SimpleState {
    public static func shown(_ state: AgentState) -> AgentState {
        switch state {
        case .running, .starting: return .running
        case .teamWorking: return .teamWorking
        case .limited: return .limited
        case .question, .approval: return state
        case .idle, .exited, .unknown: return .idle
        }
    }

    /// Simple's working line shows while the agent works or starts, or while
    /// a message just sent into a chat whose agent had exited resumes it: an
    /// owner message within the last two minutes with nothing from the agent after it.
    public static func working(state: AgentState, messages: [Message], now: Date) -> Bool {
        if state == .running || state == .starting { return true }
        // A refused or failed message started nothing.
        guard state == .exited, let last = messages.last, last.from == .owner,
            last.delivery != .rejected, last.delivery != .failed
        else { return false }
        return now.timeIntervalSince(last.date) < 120
    }
}

/// A project in Simple mode's home: its chats, flat (a team's members are
/// ordinary chats in their project), newest activity first, whether their
/// agents run or not.
public struct SimpleSection: Equatable, Sendable, Identifiable {
    public var section: TreeSection
    /// Newest first.
    public var chats: [Topic]
    public var id: String { section.id }
    public var title: String { section.title }

    public init(section: TreeSection, chats: [Topic]) {
        self.section = section
        self.chats = chats
    }

    /// The chats shown: every one working or needing the person, then the
    /// newest others up to `limit`, in the list's order, until asked for more.
    public func shown(expanded: Bool, limit: Int = SimpleHome.limit) -> [Topic] {
        let shown = treeSimpleShown(states: chats.map(\.state.rawValue), expanded: expanded, limit: UInt32(limit))
        return zip(chats, shown).filter(\.1).map(\.0)
    }

    /// How many chats "Show N more" reveals.
    public func hidden(expanded: Bool, limit: Int = SimpleHome.limit) -> Int {
        chats.count - shown(expanded: expanded, limit: limit).count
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
    /// A project's machine mark: from its listed status (a container project
    /// with no chats yet), else its group's machine; nil for a project with none.
    public static func machineMark(status: ProjectStatus?, machine: WireAgentMachine?) -> SimpleMachineMark? {
        if let status { return SimpleMachineMark(word: status == .running ? nil : status.label) }
        if let machine { return SimpleMachineMark(word: machine.state == .running ? nil : machine.state.rawValue) }
        return nil
    }

    /// Chats a project shows before "Show N more", besides those working or needing the person.
    public static let limit = 6

    /// Each of the tree's sections, flattened: no team nesting, every chat
    /// newest first by `activity`. Projects with no chats (container projects,
    /// shared ones) stay, empty, as `withProjects` adds them.
    public static func sections(_ tree: Tree, activity: (Topic) -> Int64) -> [SimpleSection] {
        tree.sections.map { section in
            // Each chat by one index, though listed beneath several managers, so it shows once.
            let (rows, listed, _) = section.kit
            let topics = listed.once
            let index = Dictionary(topics.enumerated().map { ($0.element.id, UInt32($0.offset)) }, uniquingKeysWith: { first, _ in first })
            let simple = treeSimple(
                rows: rows.map { KitTreeRow(topic: index[listed[Int($0.topic)].id]!, depth: $0.depth) },
                activity: topics.map(activity), states: topics.map(\.state.rawValue), expanded: true)
            return SimpleSection(section: section, chats: simple.chats.map { topics[Int($0)] })
        }
    }
}
