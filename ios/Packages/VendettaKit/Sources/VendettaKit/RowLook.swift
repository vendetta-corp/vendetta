import Foundation

/// What a chat's row shows, as the kit decides it (`chat_row::look`): the
/// state its mark draws, whether its picture dims, its unread dot and count,
/// the mark after its title, and what VoiceOver reads. Worked out in bulk
/// when the model changes (`looks(_:)`), and handed to the rows ready.
public struct RowLook: Equatable, Sendable {
    public enum Mark: Equatable, Sendable {
        case start
        case failed(String)
        case busy(String)
        /// It goes once its computer is back.
        case deletes(String)
    }

    public var state: AgentState
    /// Its ring has a dot: its team works.
    public var team: Bool
    public var dimmed: Bool
    public var unread: Bool
    /// From two unread; one is the dot alone.
    public var count: String?
    public var mark: Mark?
    public var spoken: String

    /// What a row is drawn from.
    public struct Facts: Hashable, Sendable {
        public var state: AgentState
        public var away = false
        public var sandboxDown = false
        public var unlinked = false
        public var muted = false
        public var kept = false
        public var unread = 0
        public var starting = false
        /// Anyone in its team, at any depth, is at work.
        public var teamWorks = false
        public var failed: String?
        /// What it says of its deletion that waits.
        public var deletion: KitDeletionNote?
        public var deleting = false
        public var stopping = false
        /// A header names it; a row reads it as stopping.
        public var forceStopping = false
        public var restarting = false
        public var interrupting = false
        public var renaming = false
        public var muting = false
        public var keeping = false
        public var teamUpdating = false
        /// Drawn in the chat's header: a force stop and an interrupt show.
        public var header = false

        public init(state: AgentState) {
            self.state = state
        }

        /// A chat's own facts; the app adds its worker's reach, the unread count and what is on its way.
        public init(_ topic: Topic) {
            state = topic.state
            sandboxDown = topic.sandbox?.dimmed == true
            unlinked = !topic.access.reachable
            muted = topic.muted
            kept = topic.kept
            starting = topic.starting
            failed = topic.declared?.failed
            deletion = topic.deletion
            stopping = topic.stoppingMs != nil
        }

        var kit: KitRowFacts {
            KitRowFacts(
                state: state.rawValue, away: away, sandboxDown: sandboxDown, unlinked: unlinked, muted: muted, kept: kept,
                unread: UInt32(clamping: max(unread, 0)), starting: starting, teamWorks: teamWorks, failed: failed, deletion: deletion, deleting: deleting, stopping: stopping,
                forceStopping: forceStopping, restarting: restarting, interrupting: interrupting, renaming: renaming, muting: muting, keeping: keeping,
                teamUpdating: teamUpdating, header: header)
        }
    }

    init(_ kit: KitRowLook) {
        state = AgentState(rawValue: kit.state) ?? .unknown
        team = kit.team
        dimmed = kit.dimmed
        unread = kit.unread
        count = kit.count
        mark =
            switch kit.mark {
            case "start": .start
            case "failed": .failed(kit.markLabel ?? "")
            case "busy": .busy(kit.markLabel ?? "")
            case "deletes": .deletes(kit.markLabel ?? "")
            default: nil
            }
        spoken = kit.spoken
    }

    /// Before the kit has said: its state, nothing else.
    public init(state: AgentState) {
        self.state = state
        team = state == .teamWorking
        dimmed = false
        unread = false
        spoken = state.label
    }

    /// Each row's look, in one crossing.
    public static func looks(_ facts: [Facts]) -> [RowLook] {
        facts.isEmpty ? [] : rowLooks(rows: facts.map(\.kit)).map(RowLook.init)
    }
}

extension RowLook {
    /// The kit's words for marks drawn apart from a chat's row, as a history entry's or a chat
    /// header's: asked once.
    public struct Words: Sendable {
        public var deleting: String
        public var stopping: String
        public var forceStopping: String
        public var restarting: String
        public var interrupting: String
        public var renaming: String
        public var muting: String
        public var unmuting: String
        public var keeping: String
        public var unkeeping: String

        /// Muting it, or unmuting, as its mute is on its way.
        public func muting(muted: Bool) -> String { muted ? unmuting : muting }
        /// Keeping it, or no longer, as its keep is on its way.
        public func keeping(kept: Bool) -> String { kept ? unkeeping : keeping }
    }

    public static let words: Words = {
        func busy(_ set: (inout Facts) -> Void) -> Facts {
            var facts = Facts(state: .idle)
            facts.header = true
            set(&facts)
            return facts
        }
        let labels = looks([
            busy { $0.deleting = true }, busy { $0.stopping = true }, busy { $0.forceStopping = true },
            busy { $0.restarting = true }, busy { $0.interrupting = true }, busy { $0.renaming = true }, busy { $0.muting = true }, busy { $0.muting = true; $0.muted = true },
            busy { $0.keeping = true }, busy { $0.keeping = true; $0.kept = true },
        ]).map { look -> String in
            if case .busy(let label)? = look.mark { return label }
            return ""
        }
        return Words(
            deleting: labels[0], stopping: labels[1], forceStopping: labels[2], restarting: labels[3],
            interrupting: labels[4], renaming: labels[5], muting: labels[6], unmuting: labels[7], keeping: labels[8],
            unkeeping: labels[9])
    }()
}

/// A manager's team strip, as the kit words it (`chat_row::team_fold`).
public struct TeamFoldWords: Equatable, Sendable {
    public var summary: String
    public var action: String
    /// Folded, its members by state in the counts' order; open, none.
    public var counts: [ProjectSummary.Count]

    /// A team's words open and folded.
    public struct Pair: Equatable, Sendable {
        public var open: TeamFoldWords
        public var folded: TeamFoldWords

        public func callAsFunction(folded: Bool) -> TeamFoldWords { folded ? self.folded : open }
    }

    init(_ kit: KitTeamFold) {
        summary = kit.summary
        action = kit.action
        counts = kit.counts.map(ProjectSummary.Count.init)
    }

    /// Each section's teams, at any depth, by their managers' chats: their members each once.
    /// One crossing for them all.
    public static func of(_ sections: [[TreeRow]]) -> [[String: Pair]] {
        var managers: [(section: Int, id: String, members: [String])] = []
        func walk(_ rows: [TreeRow], _ section: Int) {
            for row in rows where !row.team.isEmpty {
                managers.append((section, row.id, row.members.map(\.state.rawValue)))
                walk(row.team, section)
            }
        }
        for (at, rows) in sections.enumerated() { walk(rows, at) }
        var out = [[String: Pair]](repeating: [:], count: sections.count)
        guard !managers.isEmpty else { return out }
        let words = teamFolds(teams: managers.flatMap { [KitTeam(members: $0.members, folded: false), KitTeam(members: $0.members, folded: true)] })
            .map(TeamFoldWords.init)
        for (at, manager) in managers.enumerated() where out[manager.section][manager.id] == nil {
            out[manager.section][manager.id] = Pair(open: words[2 * at], folded: words[2 * at + 1])
        }
        return out
    }
}

extension ProjectSummary.Count {
    init(_ kit: KitStateCount) {
        self.init(state: AgentState(rawValue: kit.state) ?? .unknown, count: Int(kit.count))
    }
}

extension AgentState {
    /// The order states are counted in, the kit's: what needs the owner first, exited last.
    public static let counted: [AgentState] = countedStates().compactMap(AgentState.init(rawValue:))
}
