import Foundation

/// What a declared agent or file schedule runs, as `project_files` details
/// it, for the owner to see before trusting or approving. Every field is
/// optional: a worker that doesn't send it leaves it out of the summary.
public struct DeclaredDetail: Equatable, Sendable, Hashable {
    public var provider: String?
    public var model: String?
    public var effort: String?
    /// The agent starts as a manager.
    public var manages = false
    public var cron: String?
    public var at: String?
    public var timezone: String?
    /// A schedule's target: `new`, `reuse`, or `agent`.
    public var target: String?
    /// The declared agent a schedule prompts.
    public var agent: String?
    public var cwd: String?

    public init() {}

    init(json: JSON) {
        func text(_ key: String) -> String? { json[key].string.flatMap { $0.isEmpty ? nil : $0 } }
        provider = text("provider")
        model = text("model")
        effort = text("effort")
        manages = json["manages"].bool ?? !(json["manages"].array ?? []).isEmpty
        cron = text("cron")
        at = text("at")
        timezone = text("timezone")
        target = text("target")
        agent = text("agent")
        cwd = text("cwd")
    }

    /// An agent's run: its provider, model, effort, and whether it manages.
    public var agentLine: String {
        var parts = [provider, model, effort].compactMap { $0 }
        if manages { parts.append("manages a team") }
        if let cwd, cwd != "." { parts.append("in \(cwd)") }
        return parts.joined(separator: " · ")
    }

    /// A schedule's timing, whom it prompts, and where.
    public var scheduleLine: String {
        var parts: [String] = []
        if let cron {
            parts.append("cron \(cron)" + (timezone.map { " (\($0))" } ?? ""))
        } else if let at {
            parts.append("once at \(at)")
        } else if provider != nil || target != nil || agent != nil {
            parts.append("run by hand or webhook")
        }
        if let agent {
            parts.append("prompts \(agent)")
        } else {
            switch target {
            case "reuse": parts.append("same agent each run")
            case "new": parts.append("new agent each run")
            case let other?: parts.append(other)
            case nil: break
            }
            if let provider { parts.append(provider) }
        }
        if let cwd, cwd != "." { parts.append("in \(cwd)") }
        return parts.joined(separator: " · ")
    }
}

/// A project's `muxscope.toml` as `project_files` lists it (docs/project-file.md):
/// whether its folder is trusted, its agents' states, and what waits for approval.
public struct ProjectFile: Equatable, Sendable, Identifiable {
    public enum State: String, Sendable {
        case untrusted, invalid, missing, trusted

        public var label: String {
            switch self {
            case .untrusted: "Not trusted"
            case .invalid: "Invalid"
            case .missing: "Missing"
            case .trusted: "Trusted"
            }
        }
    }

    /// One agent the file declares.
    public struct Agent: Equatable, Sendable, Identifiable {
        public enum State: String, Sendable {
            case running, starting, waiting, paused, failed, superseded
            case awaitingApproval = "awaiting_approval"
            case untrusted

            public var label: String {
                switch self {
                case .running: "Running"
                case .starting: "Starting"
                case .waiting: "Waiting to start"
                case .paused: "Paused"
                case .failed: "Failed"
                case .superseded: "Superseded"
                case .awaitingApproval: "Awaiting approval"
                case .untrusted: "Not trusted"
                }
            }
        }

        public var id: String
        public var name: String?
        public var state: State
        public var reason: String?
        public var conversationKey: String?
        /// The id of the declared agent whose team it is in.
        public var manager: String?
        /// What it runs with.
        public var run = DeclaredDetail()

        public init(
            id: String, name: String? = nil, state: State, reason: String? = nil, conversationKey: String? = nil,
            manager: String? = nil
        ) {
            self.id = id
            self.name = name
            self.state = state
            self.reason = reason
            self.conversationKey = conversationKey
            self.manager = manager
        }

        init?(json: JSON) {
            guard let id = json["id"].string, let state = State(rawValue: json["state"].string ?? "") else { return nil }
            self.init(
                id: id, name: json["name"].string, state: state, reason: json["reason"].string,
                conversationKey: json["conversation_key"].string, manager: json["manager"].string)
            run = DeclaredDetail(json: json)
        }

        public var title: String { name?.isEmpty == false ? name! : id }

        /// Paused or failed: Start clears it, and the next pass starts it.
        public var startable: Bool { state == .paused || state == .failed }

        /// Its state in words, with why where the worker says.
        public var detail: String {
            reason.map { "\(state.label) · \(DeclaredReason.label($0))" } ?? state.label
        }
    }

    /// An agent or schedule the trusted file added since, waiting for the owner.
    public struct Pending: Equatable, Sendable, Hashable, Identifiable {
        public var kind: String
        public var id: String
        public var name: String?
        /// What it runs with or when.
        public var run = DeclaredDetail()

        public init(kind: String, id: String) {
            self.kind = kind
            self.id = id
        }

        public var label: String { kind == "agent" ? "Agent \(id)" : kind == "schedule" ? "Schedule \(id)" : "\(kind) \(id)" }
    }

    public var folder: String
    public var project: String
    /// What the owner was shown; trusting and approving send it back.
    public var hash: String
    public var state: State
    public var error: String?
    public var agents: [Agent]
    public var schedules: [String]
    /// Each schedule's detail by id, where the worker sends it.
    public var scheduleDetails: [String: DeclaredDetail] = [:]
    public var pending: [Pending]
    public var id: String { folder }

    public init(
        folder: String, project: String, hash: String = "", state: State, error: String? = nil, agents: [Agent] = [],
        schedules: [String] = [], pending: [Pending] = []
    ) {
        self.folder = folder
        self.project = project
        self.hash = hash
        self.state = state
        self.error = error
        self.agents = agents
        self.schedules = schedules
        self.pending = pending
    }

    public init?(json: JSON) {
        guard let folder = json["folder"].string, let project = json["project"].string,
            let state = State(rawValue: json["state"].string ?? "")
        else { return nil }
        self.init(
            folder: folder, project: project, hash: json["hash"].string ?? "", state: state, error: json["error"].string,
            agents: (json["agents"].array ?? []).compactMap(Agent.init(json:)),
            // An id, or an object with its id and detail.
            schedules: (json["schedules"].array ?? []).compactMap { $0.string ?? $0["id"].string },
            pending: (json["pending"].array ?? []).compactMap { item in
                guard let kind = item["kind"].string, let id = item["id"].string else { return nil }
                var pending = Pending(kind: kind, id: id)
                pending.name = item["name"].string
                pending.run = DeclaredDetail(json: item)
                return pending
            })
        for item in json["schedules"].array ?? [] {
            if let id = item["id"].string { scheduleDetails[id] = DeclaredDetail(json: item) }
        }
    }

    /// What the owner should know about the file, under its state.
    public var note: String {
        switch state {
        case .untrusted: "Nothing in it runs until you trust this folder."
        case .invalid: error ?? "It doesn't check, so nothing changed from it."
        case .missing: "It's gone or empty. What it declared runs on as it was."
        case .trusted: pending.isEmpty ? "Its agents always run, and its schedules run." : "Added since you trusted it, waiting for you:"
        }
    }

    /// A pending item by its agent's name where the file gives one.
    public func label(_ item: Pending) -> String {
        if item.kind == "agent", let name = item.name ?? agents.first(where: { $0.id == item.id })?.name, !name.isEmpty {
            return "Agent \(name)"
        }
        return item.label
    }

    /// What an approval starts or schedules: an agent's run and team, a schedule's timing and target.
    public func runLine(_ item: Pending) -> String {
        guard item.kind == "agent" else {
            return item.run == DeclaredDetail() ? scheduleDetails[item.id]?.scheduleLine ?? "" : item.run.scheduleLine
        }
        let agent = agents.first { $0.id == item.id }
        var parts = [item.run == DeclaredDetail() ? agent?.run.agentLine ?? "" : item.run.agentLine].filter { !$0.isEmpty }
        if let manager = agent?.manager {
            parts.append("in \(agents.first { $0.id == manager }?.title ?? manager)'s team")
        }
        return parts.joined(separator: " · ")
    }

    /// One line for what an approval starts or schedules: its label and run.
    public func summary(_ item: Pending) -> String {
        let line = runLine(item)
        return line.isEmpty ? label(item) : "\(label(item)): \(line)"
    }

    /// Exactly what trusting starts and schedules, one line each.
    public var trustSummary: [String] {
        agents.filter { $0.state != .superseded }.map { agent in
            var parts = [agent.run.agentLine].filter { !$0.isEmpty }
            if let manager = agent.manager {
                parts.append("in \(agents.first { $0.id == manager }?.title ?? manager)'s team")
            }
            return "Agent \(agent.title)" + (parts.isEmpty ? "" : ": " + parts.joined(separator: " · "))
        }
            + schedules.map { id in
                let line = scheduleDetails[id]?.scheduleLine ?? ""
                return "Schedule \(id)" + (line.isEmpty ? "" : ": \(line)")
            }
    }

    /// Needs the owner: waiting for trust, invalid, missing, or with items to approve.
    public var needsOwner: Bool { state != .trusted || !pending.isEmpty }

    /// `agents` `trust_project`, with the hash shown.
    public func trust(_ trusted: Bool = true) -> JSON {
        ["folder": .string(folder), "trusted": .bool(trusted), "hash": .string(hash)]
    }

    /// `agents` `approve_project_item`, with the hash shown.
    public func approve(_ item: Pending) -> JSON {
        ["folder": .string(folder), "kind": .string(item.kind), "id": .string(item.id), "hash": .string(hash)]
    }

    /// `agents` `start_declared`.
    public static func start(folder: String, id: String) -> JSON {
        ["folder": .string(folder), "id": .string(id)]
    }

    /// The worker refused a trust or approval because the file changed since
    /// it was shown: the app reads the files again and says so.
    public static func changed(_ message: String?) -> Bool {
        message?.hasPrefix("changed") == true
    }

    public static let changedMessage = "muxscope.toml changed since it was shown. Look at it again."
}

/// Why a declared agent failed, as the worker words it.
public enum DeclaredReason {
    public static func label(_ reason: String) -> String {
        switch reason {
        case "crash_loop": "kept exiting"
        case "start_uncertain": "start uncertain"
        default: reason
        }
    }
}

extension WireDeclared {
    /// Paused or failed: the owner starts it again.
    public var startable: Bool { paused || failed != nil }

    /// Paused or failed, in words; nil while it runs as declared.
    public var stateLabel: String? {
        if let failed { return "Failed · \(DeclaredReason.label(failed))" }
        return paused ? "Paused" : nil
    }
}

extension Topic {
    static let placeholderPrefix = "declared:"

    /// A declared agent with no chat yet, drawn in its project from its file.
    public var isPlaceholder: Bool { id.hasPrefix(Self.placeholderPrefix) }

    /// The row a declared agent with no chat shows as: its name, a state the
    /// lists sort by, and its declaration.
    init(placeholder agent: ProjectFile.Agent, in file: ProjectFile, manager: Bool) {
        let state: AgentState =
            switch agent.state {
            case .running: .running
            case .starting, .waiting: .starting
            default: .exited
            }
        self.init(
            id: Self.placeholderPrefix + file.folder + "#" + agent.id, title: agent.title, state: state, manager: manager,
            muted: agent.manager != nil,
            declared: WireDeclared(
                folder: file.folder, id: agent.id, paused: agent.state == .paused,
                failed: agent.state == .failed ? agent.reason ?? "failed" : nil))
    }
}

/// Every project file, as the last `project_files` reply or event listed them.
public struct ProjectFiles: Equatable, Sendable {
    public var files: [ProjectFile]

    public init(files: [ProjectFile] = []) {
        self.files = files
    }

    /// A `project_files` reply's or event's `files`; one the app can't read is left out.
    public init(json: JSON) {
        files = (json["files"].array ?? []).compactMap(ProjectFile.init(json:))
    }

    public func files(in project: String) -> [ProjectFile] {
        files.filter { $0.project == project }
    }

    public func agent(_ declared: WireDeclared?) -> ProjectFile.Agent? {
        guard let declared else { return nil }
        return files.first { $0.folder == declared.folder }?.agents.first { $0.id == declared.id }
    }

    /// The project's section with each declared agent no chat shows added as
    /// a placeholder, in its declared manager's team, at any depth. A chat
    /// shows an agent when it carries the agent's declaration, or is the
    /// conversation `history` names by its key. Superseded agents are left
    /// out: their conversation runs on as an ordinary chat.
    public func placing(_ section: TreeSection?, project: String, history: [HistoryEntry] = []) -> TreeSection? {
        let files = files(in: project)
        guard !files.isEmpty else { return section }
        var section = section ?? TreeSection(id: project, title: project, rows: [])
        let shown = section.topics
        let chatKeys = Dictionary(
            history.compactMap { entry in entry.topic.map { (entry.conversationKey, $0) } }, uniquingKeysWith: { a, _ in a })
        let shownIds = Set(shown.map(\.id))
        for file in files {
            // Each declared agent's chat in this section, by its declaration or conversation.
            var chat: [String: String] = [:]
            for topic in shown {
                if let declared = topic.declared, declared.folder == file.folder { chat[declared.id] = topic.id }
            }
            for agent in file.agents where chat[agent.id] == nil {
                if let key = agent.conversationKey, let topic = chatKeys[key], shownIds.contains(topic) { chat[agent.id] = topic }
            }
            let missing = file.agents.filter { chat[$0.id] == nil && $0.state != .superseded }
            guard !missing.isEmpty else { continue }
            let managers = Set(file.agents.compactMap(\.manager))
            let missingIds = Set(missing.map(\.id))
            func row(_ agent: ProjectFile.Agent, depth: Int) -> TreeRow {
                var topic = Topic(placeholder: agent, in: file, manager: managers.contains(agent.id))
                topic.managedBy = agent.manager.flatMap { chat[$0] ?? (missingIds.contains($0) ? Self.placeholderId(file, $0) : nil) }
                let team = depth >= Tree.deepest ? [] : missing.filter { $0.manager == agent.id }.map { row($0, depth: depth + 1) }
                return TreeRow(topic: topic, team: team)
            }
            for agent in missing where agent.manager.map({ !missingIds.contains($0) }) ?? true {
                let placed = row(agent, depth: 1)
                if let manager = agent.manager.flatMap({ chat[$0] }), Self.attach(placed, to: manager, in: &section.rows) {
                    continue
                }
                section.rows.append(placed)
            }
        }
        return section
    }

    static func placeholderId(_ file: ProjectFile, _ id: String) -> String {
        Topic.placeholderPrefix + file.folder + "#" + id
    }

    /// Adds `row` to the team of the chat `manager` wherever it is; false when it isn't there.
    static func attach(_ row: TreeRow, to manager: String, in rows: inout [TreeRow]) -> Bool {
        for index in rows.indices {
            if rows[index].id == manager {
                rows[index].team.append(row)
                return true
            }
            if attach(row, to: manager, in: &rows[index].team) { return true }
        }
        return false
    }
}

/// How a stop is worded for a chat: a declared agent's stop pauses it.
public struct StopWording: Equatable, Sendable {
    public var verb: String
    public var button: String
    public var message: String

    public init(_ topic: Topic?) {
        if topic?.declared != nil {
            verb = "Pause"
            button = "Pause Agent"
            message = "Its project's muxscope.toml keeps it running. Pausing ends the process, and Muxscope won't start it again until you start it."
        } else {
            verb = "Stop"
            button = "Stop Agent"
            message = "The agent process exits; its conversation is kept and can be resumed from History."
        }
    }
}
