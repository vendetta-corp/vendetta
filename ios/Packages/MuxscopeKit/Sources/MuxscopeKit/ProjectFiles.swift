import Foundation

extension WireProjectFileState {
    public var label: String {
        switch self {
        case .untrusted: "Not trusted"
        case .invalid: "Invalid"
        case .missing: "Missing"
        case .trusted: "Trusted"
        }
    }
}

extension WireDeclaredState {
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

extension WireDeclaredAgent: Identifiable {
    public var title: String { name?.isEmpty == false ? name! : id }

    /// Paused or failed: Start clears it, and the next pass starts it.
    public var startable: Bool { state == .paused || state == .failed }

    /// Its state in words, with why where the worker says.
    public var detail: String {
        reason.map { "\(state.label) · \(DeclaredReason.label($0))" } ?? state.label
    }

    /// What it runs with: its provider, model, effort, and whether it leads a team.
    public var run: String {
        var parts = [provider] + [model, effort].compactMap { $0 }
        if manages == true { parts.append("manages a team") }
        return parts.joined(separator: " · ")
    }
}

extension WireFileSchedule: Identifiable {
    /// When it runs, whom it prompts, and where.
    public var run: String {
        var parts: [String] = []
        if let cron {
            parts.append("cron \(cron)" + (timezone.map { " (\($0))" } ?? ""))
        } else if let at {
            parts.append("once at \(at)")
        } else {
            parts.append("run by hand or webhook")
        }
        if let agent {
            parts.append("prompts \(agent)")
        } else {
            parts.append(reuse == true ? "same agent each run" : "new agent each run")
            parts.append(provider)
            if let cwd { parts.append("in \(cwd)") }
        }
        return parts.joined(separator: " · ")
    }
}

extension WirePendingItem: Identifiable {
    /// Its kind and id: an agent and a schedule may share an id.
    public var key: String { "\(kind):\(id)" }
}

/// A project's `muxscope.toml` as `project_files` lists it (docs/project-file.md):
/// whether its folder is trusted, its agents' states, and what waits for approval.
public struct ProjectFile: Equatable, Sendable, Identifiable {
    public typealias State = WireProjectFileState
    public typealias Agent = WireDeclaredAgent
    public typealias Pending = WirePendingItem

    public var folder: String
    public var project: String
    /// What the owner was shown; trusting and approving send it back.
    public var hash: String
    public var state: State
    /// Its folder is trusted: an `invalid` file's always is, an `untrusted` one's never.
    public var trusted: Bool
    /// Why it doesn't check; an untrusted file that doesn't check is `untrusted` with one.
    public var error: String?
    /// Its agents and schedules: the file's when it checks, else those in effect.
    public var agents: [Agent]
    public var schedules: [WireFileSchedule]
    public var pending: [Pending]
    public var id: String { folder }

    public init(wire: WireProjectFile) {
        folder = wire.folder
        project = wire.project
        hash = wire.hash ?? ""
        state = wire.state
        trusted = wire.trusted ?? false
        error = wire.error
        agents = wire.agents ?? []
        schedules = wire.schedules ?? []
        pending = wire.pending ?? []
    }

    /// What the owner should know about the file, under its state; its `error` shows apart.
    public var note: String {
        switch state {
        case .untrusted:
            error == nil ? "Nothing in it runs until you trust this folder." : "It doesn't check, so it can't be trusted yet. Fix the file first."
        case .invalid: "It doesn't check, so nothing changed from it. What it declared runs on as it was."
        case .missing: "It's gone or empty. What it declared runs on as it was."
        case .trusted: pending.isEmpty ? "Its agents always run, and its schedules run." : "Added since you trusted it, waiting for you:"
        }
    }

    /// Trust is offered only for an untrusted folder whose file checks.
    public var canTrust: Bool { !trusted && error == nil }

    /// Untrust is offered only for a trusted folder, whatever its file's state.
    public var canUntrust: Bool { trusted }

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

    /// A pending item as listed: an agent by its name.
    public func label(_ item: Pending) -> String {
        if let agent = item.agent { return "Agent \(agent.title)" }
        return item.kind == "schedule" ? "Schedule \(item.id)" : "\(item.kind) \(item.id)"
    }

    /// An agent's run and the team it joins.
    public func run(_ agent: Agent) -> String {
        var parts = [agent.run]
        if let manager = agent.manager {
            let declared = agents.first { $0.id == manager } ?? pending.compactMap(\.agent).first { $0.id == manager }
            parts.append("in \(declared?.title ?? manager)'s team")
        }
        return parts.joined(separator: " · ")
    }

    /// What approving an item starts or schedules.
    public func runLine(_ item: Pending) -> String {
        item.agent.map(run) ?? item.schedule?.run ?? ""
    }

    /// One line for an item: its label and run.
    public func summary(_ item: Pending) -> String {
        let line = runLine(item)
        return line.isEmpty ? label(item) : "\(label(item)): \(line)"
    }

    /// Exactly what trusting starts and schedules, one line each.
    public var trustSummary: [String] {
        agents.filter { $0.state != .superseded }.map { "Agent \($0.title): \(run($0))" }
            + schedules.map { "Schedule \($0.id): \($0.run)" }
    }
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
    init(placeholder agent: WireDeclaredAgent, in file: ProjectFile, manager: Bool) {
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
        files = ChatState.each(json["files"], WireProjectFile.self).map(ProjectFile.init(wire:))
    }

    public func files(in project: String) -> [ProjectFile] {
        files.filter { $0.project == project }
    }

    public func agent(_ declared: WireDeclared?) -> WireDeclaredAgent? {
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
                if let key = agent.conversation_key, let topic = chatKeys[key], shownIds.contains(topic) { chat[agent.id] = topic }
            }
            let missing = file.agents.filter { chat[$0.id] == nil && $0.state != .superseded }
            guard !missing.isEmpty else { continue }
            let managers = Set(file.agents.compactMap(\.manager)).union(file.agents.filter { $0.manages == true }.map(\.id))
            let missingIds = Set(missing.map(\.id))
            func row(_ agent: WireDeclaredAgent, depth: Int) -> TreeRow {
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
