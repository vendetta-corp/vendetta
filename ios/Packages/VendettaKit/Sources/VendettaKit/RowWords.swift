import Foundation

/// One piece of where an agent runs and on what, in the order it reads
/// (`place::Part`): "arch", "home", "vendetta", "fix-login", "under Docs lead".
public struct PlacePart: Codable, Hashable, Sendable {
    public enum Kind: String, Codable, Sendable { case host, sandbox, project, branch, manager }
    public var kind: Kind
    /// All of it: "garden stopped on lab".
    public var text: String
    /// Its name alone, the state it is in, and what a sandbox is on.
    public var name: String
    public var word: String?
    public var on: String?
    /// It says something is wrong: an unreachable host, a stopped sandbox.
    public var down = false

    public init(kind: Kind, text: String, name: String? = nil, on: String? = nil, down: Bool = false) {
        self.kind = kind
        self.text = text
        self.name = name ?? text
        self.on = on
        self.down = down
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        kind = try values.decode(Kind.self, forKey: .kind)
        text = try values.decode(String.self, forKey: .text)
        name = try values.decode(String.self, forKey: .name)
        word = try values.decodeIfPresent(String.self, forKey: .word)
        on = try values.decodeIfPresent(String.self, forKey: .on)
        down = try values.decodeIfPresent(Bool.self, forKey: .down) ?? false
    }

    /// What the line is made of.
    public struct Facts: Encodable, Hashable, Sendable {
        public var host: String?
        /// The host can't be reached.
        public var away = false
        public var sandbox: String?
        public var sandboxState: String?
        /// The computer or cluster the sandbox is on, where that is not the host.
        public var sandboxHost: String?
        public var project: String?
        /// Who shares the project with the owner.
        public var sharedBy: String?
        public var branch: String?
        /// Its manager's name.
        public var manager: String?

        public init() {}
    }

    public static func line(_ facts: Facts) -> [PlacePart] {
        RowWords.ask(facts) { placeLine(json: $0) } ?? []
    }

    /// A line and the room for it (`place_fit::Fit`).
    public struct Fit: Encodable, Hashable, Sendable {
        public var parts: [PlacePart]
        public var room: Double
        /// How wide each letter is; without any, all are 1.
        public var advances: [String: Double]
        /// How wide a sandbox's box is, with the gap after it.
        public var box: Double
        public var between: String
        /// A chat's title, over a message box that says the state too.
        public var title: Bool

        public init(parts: [PlacePart], room: Double, advances: [String: Double] = [:], box: Double = 0, between: String = " · ", title: Bool = false) {
            self.parts = parts
            self.room = room
            self.advances = advances
            self.box = box
            self.between = between
            self.title = title
        }

        /// The line cut to that room.
        public var cut: [PlacePart] { RowWords.ask(self) { placeFit(json: $0) } ?? parts }
    }

    /// A computer's name in at most `letters`, cut in its middle: "rack-2-e…-node-a".
    public static func computer(_ name: String, letters: Int) -> String {
        Fit(parts: [PlacePart(kind: .host, text: name)], room: Double(letters)).cut.first?.text ?? name
    }

    /// Where a conversation with no chat here ran: its sandbox and its project. A row asks while it draws,
    /// so each place is worded once.
    @MainActor public static func of(sandbox: WireAgentSandbox?, project: String, shared: WireSharedFrom?) -> [PlacePart] {
        var facts = Facts()
        facts.sandbox = sandbox?.name
        facts.sandboxState = sandbox?.state.rawValue
        facts.sandboxHost = sandbox?.host
        facts.project = project
        facts.sharedBy = shared?.by
        if let worded = worded[facts] { return worded }
        let parts = line(facts)
        worded[facts] = parts
        return parts
    }

    @MainActor private static var worded: [Facts: [PlacePart]] = [:]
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
    /// Under it, on lines of its own: why its sandbox stopped, and what starts it.
    public var why: String?
    /// The app counts up from here beside the text; nil where the text says the time.
    public var sinceMs: Int64?

    public init(state: AgentState, text: String, why: String? = nil, sinceMs: Int64? = nil) {
        self.state = state
        self.text = text
        self.why = why
        self.sinceMs = sinceMs
    }

    public struct Facts: Encodable, Hashable, Sendable {
        public struct Call: Encodable, Hashable, Sendable {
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
        public var sandboxState: String?
        /// The host its sandbox is on, where that is not its computer.
        public var sandboxHost: String?
        /// Why it does not run, in the worker's words.
        public var sandboxReason: String?
        /// A card in the chat takes the answer it waits for: the card says so.
        public var asked = false
        /// Who shares it: an approval of its agent is theirs to give.
        public var sharer: String?
        /// The plan's step in hand.
        public var step: String?
        /// The newest tool call of a running turn.
        public var call: Call?
        public var team: [String] = []
        /// Background jobs that keep an ended turn going, and since when.
        public var jobs = 0
        public var jobsSinceMs: Int64?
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
        var why: String?
        var sinceMs: Int64?
    }

    public static func of(_ facts: Facts) -> StripLine? {
        let shown: Shown? = RowWords.ask(facts) { stripLine(json: $0) }
        return shown.map { StripLine(state: AgentState(rawValue: $0.state) ?? .unknown, text: $0.text, why: $0.why, sinceMs: $0.sinceMs) }
    }
}
