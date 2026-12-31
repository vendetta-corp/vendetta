import Foundation

/// One piece of where an agent runs and on what, in the order it reads
/// (`place::Part`): "arch", "home", "vendetta", "fix-login", "under Docs lead".
public struct PlacePart: Decodable, Equatable, Sendable {
    public enum Kind: String, Decodable, Sendable { case host, sandbox, project, branch, manager, agents }
    public var kind: Kind
    public var text: String
    /// It says something is wrong: an unreachable host, a stopped sandbox.
    public var down = false
    /// The host is a run, drawn with its kind's mark; the app sets it, from `workers` or the chat's start.
    public var run: WireRunKind?

    public init(kind: Kind, text: String, down: Bool = false, run: WireRunKind? = nil) {
        self.kind = kind
        self.text = text
        self.down = down
        self.run = run
    }

    private enum Key: String, CodingKey { case kind, text, down }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Key.self)
        kind = try values.decode(Kind.self, forKey: .kind)
        text = try values.decode(String.self, forKey: .text)
        down = try values.decodeIfPresent(Bool.self, forKey: .down) ?? false
    }

    /// What the line is made of.
    public struct Facts: Encodable, Hashable, Sendable {
        public var host: String?
        /// The host can't be reached.
        public var away = false
        public var sandbox: String?
        /// Why the sandbox is down: "stopped".
        public var sandboxDown: String?
        public var project: String?
        /// Who shares the project with the owner.
        public var sharedBy: String?
        public var branch: String?
        /// Its manager's name.
        public var manager: String?
        /// A group's, which runs nowhere: its line names them.
        public var members: [WireGroupMember]?

        public init() {}
    }

    public static func line(_ facts: Facts) -> [PlacePart] {
        RowWords.ask(facts) { placeLine(json: $0) } ?? []
    }

    /// Where a conversation with no chat here ran: its sandbox and its project. A row asks while it draws,
    /// so each place is worded once.
    @MainActor public static func of(sandbox: WireAgentSandbox?, project: String, shared: WireSharedFrom?) -> [PlacePart] {
        var facts = Facts()
        facts.sandbox = sandbox?.name
        facts.sandboxDown = sandbox?.stateLabel
        facts.project = project
        facts.sharedBy = shared?.by
        if let worded = worded[facts] { return worded }
        let parts = line(facts)
        worded[facts] = parts
        return parts
    }

    @MainActor private static var worded: [Facts: [PlacePart]] = [:]
}

extension WireGroupMember: Hashable {
    public func hash(into hasher: inout Hasher) {
        hasher.combine(no)
        hasher.combine(name)
    }
}

extension HistoryEntry {
    /// Its project as lists title it (`ProjectGroup.title`).
    public var projectTitle: String { ProjectGroup.title(project, sharedBy: shared?.by) }

    @MainActor public var place: [PlacePart] { PlacePart.of(sandbox: sandbox, project: project, shared: shared) }
}

/// What a chat's row says in words beneath its title (`chat_row::words`).
public struct RowWords: Decodable, Equatable, Sendable {
    public struct Team: Decodable, Equatable, Sendable {
        public var text: String
        public var tone: Tone
    }

    public enum Tone: String, Decodable, Sendable { case live, ready, ask, alarm, limit, quiet }

    /// What it waits on the owner for, or when its limit resets.
    public var ask: String?
    /// A manager's team: "2 of 4 working".
    public var team: Team?
    /// "3 subagents".
    public var subagents: String?
    /// A finished chat's last words, while they are unread; the Master's always.
    public var last: String?
    /// Put away or over: its row says its name alone. Nil for any other.
    public var rests: Bool?

    public init() {}

    public struct Facts: Encodable, Hashable, Sendable {
        public var state: String
        /// What it asks the owner (`ChatState.asking`), else its newest message's words.
        public var preview: String?
        public var resetsMs: Int64?
        public var nowMs: Int64 = 0
        /// The states of everyone in its team, at any depth.
        public var team: [String] = []
        public var subagents = 0
        public var master = false
        public var unread = false
        /// Its agent is starting, or failed to.
        public var starting = false
        /// Settled, or snoozed until later.
        public var putAway = false

        public init(state: AgentState) { self.state = state.rawValue }
    }

    public static func of(_ facts: Facts) -> RowWords {
        ask(facts) { rowWords(json: $0) } ?? RowWords()
    }

    /// Facts to the kit and its answer back, as JSON.
    static func ask<In: Encodable, Out: Decodable>(_ facts: In, _ kit: (String) -> String?) -> Out? {
        guard let data = try? JSONEncoder().encode(facts), let text = kit(String(decoding: data, as: UTF8.self)) else { return nil }
        return try? JSONDecoder().decode(Out.self, from: Data(text.utf8))
    }
}

/// The line on a message box's top edge, whenever the agent isn't simply ready (`chat_row::strip`):
/// "Editing session.ts", "Waiting for your answer", "arch is unreachable".
public struct StripLine: Equatable, Sendable {
    public var state: AgentState
    public var text: String
    /// The app counts up from here beside the text; nil where the text says the time.
    public var sinceMs: Int64?
    /// The chat a tap on the words opens: the member a team waits for or works through.
    public var opens: String?

    public init(state: AgentState, text: String, sinceMs: Int64? = nil, opens: String? = nil) {
        self.state = state
        self.text = text
        self.sinceMs = sinceMs
        self.opens = opens
    }

    public struct Facts: Encodable, Equatable, Sendable {
        public struct Call: Encodable, Equatable, Sendable {
            public var name: String
            public var detail: String?

            public init(name: String, detail: String?) {
                self.name = name
                self.detail = detail
            }
        }

        public var state: String
        /// Its host's name, when it can't be reached.
        public var away: String?
        public var sandbox: String?
        public var sandboxDown: String?
        /// A card in the chat takes the answer it waits for: the card says so.
        public var asked = false
        /// Who shares it: an approval of its agent is theirs to give.
        public var sharer: String?
        /// The plan's step in hand.
        public var step: String?
        /// The newest tool call of a running turn.
        public var call: Call?
        /// Whom an idle manager's team waits for or works through, as the server words it.
        public var member: WireTopicMember?
        /// Background jobs that keep an ended turn going, and since when.
        public var jobs = 0
        public var jobsSinceMs: Int64?
        /// Since when it compacts its conversation.
        public var compactingMs: Int64?
        public var resetsMs: Int64?
        /// When the turn started, or when it began to wait.
        public var sinceMs: Int64?
        /// An ended conversation that a message can't start again.
        public var over = false
        public var nowMs: Int64 = 0

        public init(state: AgentState) { self.state = state.rawValue }
    }

    private struct Shown: Decodable {
        var state: String
        var text: String
        var sinceMs: Int64?
        var opens: String?
    }

    public static func of(_ facts: Facts) -> StripLine? {
        let shown: Shown? = RowWords.ask(facts) { stripLine(json: $0) }
        return shown.map { StripLine(state: AgentState(rawValue: $0.state) ?? .unknown, text: $0.text, sinceMs: $0.sinceMs, opens: $0.opens) }
    }
}
