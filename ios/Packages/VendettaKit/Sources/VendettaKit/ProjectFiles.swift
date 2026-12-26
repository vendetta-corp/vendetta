import Foundation

extension WireProjectFileState {
    public var label: String { fileStateLabel(state: rawValue) }
}

extension WireDeclaredState {
    public var label: String { declaredStateLabel(state: rawValue) }
}

extension WireDeclaredAgent: Identifiable {
    public var title: String { name?.isEmpty == false ? name! : id }

    /// Paused, idle-stopped, or failed: Start clears it, and the next pass starts it.
    public var startable: Bool { state == .paused || state == .idleStopped || state == .failed }

    /// Its state in words, with why where the worker says.
    public var detail: String { declaredDetail(state: state.rawValue, reason: reason) }

    /// What it runs with: its provider, model, effort, and whether it leads a team.
    public var run: String { declaredSetup(provider: provider, model: model, effort: effort, manages: manages == true) }
}

extension WireFileSchedule: Identifiable {
    var words: KitScheduleWords {
        fileScheduleWords(
            harnesses: KnownHarnesses.json,
            schedule: KitFileSchedule(
                id: id, cron: cron, at: at, timezone: timezone, agent: agent, provider: provider, reuse: reuse == true, cwd: cwd))
    }

    /// When it runs, whom it prompts, and where.
    public var run: String { words.run }
}

extension WirePendingItem: Identifiable {
    /// Its kind and id: an agent and a schedule may share an id.
    public var key: String { "\(kind):\(id)" }
}

/// A project's `vendetta.toml` as `project_files` lists it (docs/project-file.md):
/// whether its folder is trusted, its agents' states, and what waits for approval.
public struct ProjectFile: Equatable, Sendable, Identifiable {
    public typealias State = WireProjectFileState
    public typealias Agent = WireDeclaredAgent
    public typealias Pending = WirePendingItem

    public var folder: String
    /// The worker that runs it, whose folder that is.
    public var worker: String?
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
    public var id: String { Self.id(folder: folder, worker: worker) }

    /// What names one file: its folder on its worker, as two workers may each run one in the same folder.
    public static func id(folder: String, worker: String?) -> String {
        worker.map { "\($0):\(folder)" } ?? folder
    }

    /// Whether `declared`, a chat's, is by this file.
    public func declares(_ declared: WireDeclared?) -> Bool {
        declared.map { $0.folder == folder && $0.worker == worker } ?? false
    }

    /// What the kit worked out of it once: its lines and needs.
    let view: KitFileView?

    public init(wire: WireProjectFile) {
        folder = wire.folder
        worker = wire.worker
        project = wire.project
        hash = wire.hash ?? ""
        state = wire.state
        trusted = wire.trusted ?? false
        error = wire.error
        agents = wire.agents ?? []
        schedules = wire.schedules ?? []
        pending = wire.pending ?? []
        view = (try? JSONEncoder().encode(wire)).flatMap { String(data: $0, encoding: .utf8) }.flatMap(fileView)
    }

    /// What the owner should know about the file, under its state; its `error` shows apart.
    public var note: String { view?.note ?? "" }

    /// Trust is offered only for an untrusted folder whose file checks.
    public var canTrust: Bool { !trusted && error == nil }

    /// Untrust is offered only for a trusted folder, whatever its file's state.
    public var canUntrust: Bool { trusted }

    /// `agents` `trust_project`, with the hash shown.
    public func trust(_ trusted: Bool = true) -> JSON {
        named(["trusted": .bool(trusted), "hash": .string(hash)])
    }

    /// `agents` `approve_project_item`, with the hash shown.
    public func approve(_ item: Pending) -> JSON {
        named(["kind": .string(item.kind), "id": .string(item.id), "hash": .string(hash)])
    }

    /// `agents` `start_declared`, of an agent this file declares.
    public func start(_ agent: Agent) -> JSON { named(["id": .string(agent.id)]) }

    /// `agents` `start_declared`, of a chat's agent, by what the chat says declares it.
    public static func start(_ declared: WireDeclared) -> JSON {
        named(["id": .string(declared.id)], folder: declared.folder, worker: declared.worker)
    }

    /// `args` with the folder and the worker that name this file.
    private func named(_ args: [String: JSON]) -> JSON { Self.named(args, folder: folder, worker: worker) }

    private static func named(_ args: [String: JSON], folder: String, worker: String?) -> JSON {
        var args = args
        args["folder"] = .string(folder)
        if let worker { args["at"] = .string(worker) }
        return .object(args)
    }

    /// The worker a decision about it takes effect on, as its dialogs open; empty with no fleet.
    public var runsOn: String { worker.map { "It runs on \($0).\n\n" } ?? "" }

    /// The worker refused a trust or approval because the file changed since
    /// it was shown: the app reads the files again and says so.
    public static func changed(_ message: String?) -> Bool {
        message?.hasPrefix("changed") == true
    }


    /// A pending item as listed: an agent by its name.
    public func label(_ item: Pending) -> String { pendingWords(item)?.label ?? "\(item.kind) \(item.id)" }

    /// An agent's run and the team it joins.
    public func run(_ agent: Agent) -> String {
        agents.firstIndex(of: agent).flatMap { view?.agentRuns[$0] }
            ?? pending.firstIndex { $0.agent == agent }.flatMap { pendingWords(pending[$0])?.run } ?? agent.run
    }

    /// What approving an item starts or schedules.
    public func runLine(_ item: Pending) -> String { pendingWords(item)?.run ?? "" }

    /// One line for an item: its label and run.
    public func summary(_ item: Pending) -> String { pendingWords(item)?.summary ?? label(item) }

    func pendingWords(_ item: Pending) -> KitPendingWords? {
        pending.firstIndex(of: item).flatMap { index in view.flatMap { index < $0.pending.count ? $0.pending[index] : nil } }
    }

    /// Exactly what trusting starts and schedules, one line each.
    public var trustSummary: [String] { view?.trustSummary ?? [] }
}

extension WireDeclared {
    /// Paused, idle-stopped, or failed: the owner starts it again.
    public var startable: Bool { paused || idle_stopped || failed != nil }

    /// Paused, idle-stopped, or failed, in words; nil while it runs as declared.
    /// The kit's words, asked once for each state: a row's mark asks as it draws.
    public var stateLabel: String? {
        let state = DeclaredState(paused: paused, idleStopped: idle_stopped, failed: failed)
        return DeclaredState.lock.withLock {
            if let known = DeclaredState.said[state] { return known }
            let words = declaredLine(paused: paused, idleStopped: idle_stopped, failed: failed)
            // A failure's reason can be any text: start over well before it grows.
            if DeclaredState.said.count >= 1000 { DeclaredState.said.removeAll() }
            DeclaredState.said[state] = .some(words)
            return words
        }
    }
}

/// What `WireDeclared.stateLabel` words, and its words so far.
private struct DeclaredState: Hashable {
    var paused: Bool
    var idleStopped: Bool
    var failed: String?

    static let lock = NSLock()
    nonisolated(unsafe) static var said: [DeclaredState: String?] = [:]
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
            id: ProjectFiles.placeholderId(file, agent.id), title: agent.title, state: state, manager: manager,
            muted: agent.manager != nil,
            declared: WireDeclared(
                folder: file.folder, worker: file.worker, id: agent.id, paused: agent.state == .paused,
                idle_stopped: agent.state == .idleStopped, failed: agent.state == .failed ? agent.reason ?? "failed" : nil))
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
        return files.first { $0.declares(declared) }?.agents.first { $0.id == declared.id }
    }

    /// The project's section with each declared agent no chat shows added as
    /// a placeholder in its declared manager's team, as the kit places them
    /// (`declared::place`). A chat shows an agent when it carries the agent's
    /// declaration, or is the conversation `history` names by its key.
    /// Superseded agents are left out: their conversation runs on as an ordinary chat.
    public func placing(_ section: TreeSection?, project: String, history: [HistoryEntry] = []) -> TreeSection? {
        let files = files(in: project)
        guard files.contains(where: { !$0.agents.isEmpty }) else { return section }
        let section = section ?? TreeSection(id: project, title: project, rows: [])
        let flat = TreeSection.flat(section.rows)
        let wanted = Set(files.flatMap { $0.agents.compactMap(\.conversation_key) })
        let key = Placing(
            rows: flat.map { Placing.Row(id: $0.topic.id, folder: $0.topic.declared?.folder, worker: $0.topic.declared?.worker, declared: $0.topic.declared?.id, depth: $0.depth) },
            files: files.map { file in
                Placing.File(folder: file.folder, worker: file.worker, agents: file.agents.map {
                    Placing.Agent(id: $0.id, manager: $0.manager, key: $0.conversation_key, superseded: $0.state == .superseded, manages: $0.manages == true)
                })
            },
            keys: history.compactMap { entry in
                entry.topic.flatMap { wanted.contains(entry.conversationKey) ? Placing.Key(key: entry.conversationKey, topic: $0) : nil }
            })
        let placed = key.kit()
        guard placed.contains(where: { $0.chat == nil }) else { return section }
        var index = 0
        func level(_ above: Int) -> [TreeRow] {
            var found: [TreeRow] = []
            while index < placed.count, Int(placed[index].depth) > above {
                let at = placed[index]
                index += 1
                if let chat = at.chat {
                    let row = flat[Int(chat)]
                    found.append(TreeRow(topic: row.topic, team: level(Int(at.depth)), managedBy: row.managedBy, elsewhere: row.elsewhere, band: row.band))
                } else {
                    let file = files[Int(at.file)]
                    var topic = Topic(placeholder: file.agents[Int(at.agent)], in: file, manager: at.manages)
                    topic.managers = (at.managerChat ?? at.managerAgent.map { Self.placeholderId(file, $0) }).map { [$0] } ?? []
                    found.append(TreeRow(topic: topic, team: level(Int(at.depth))))
                }
            }
            return found
        }
        var placedSection = section
        placedSection.rows = level(-1)
        return TreeSection.withTeams([placedSection])[0]
    }

    /// Placing's inputs, as the kit reads them.
    struct Placing {
        struct Row {
            var id: String, folder: String?, worker: String?, declared: String?, depth: Int
        }
        struct Agent {
            var id: String, manager: String?, key: String?, superseded: Bool, manages: Bool
        }
        struct File {
            var folder: String, worker: String?, agents: [Agent]
        }
        struct Key {
            var key: String, topic: String
        }
        var rows: [Row], files: [File], keys: [Key]

        func kit() -> [KitPlaced] {
            placeDeclared(
                rows: rows.map { KitDeclaredChat(id: $0.id, folder: $0.folder, worker: $0.worker, declared: $0.declared, depth: UInt32($0.depth)) },
                files: files.map { file in
                    KitDeclaredFile(folder: file.folder, worker: file.worker, agents: file.agents.map {
                        KitDeclaredAgent(id: $0.id, manager: $0.manager, conversationKey: $0.key, superseded: $0.superseded, manages: $0.manages)
                    })
                },
                keys: keys.map { KitConversation(key: $0.key, topic: $0.topic) }, elsewhere: [])
        }
    }

    static func placeholderId(_ file: ProjectFile, _ id: String) -> String {
        Topic.placeholderPrefix + file.id + "#" + id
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
            button = "Pause agent"
            message = "Its project's vendetta.toml keeps it running. Pausing ends the process, and Vendetta won't start it again until you start it."
        } else {
            verb = "Stop"
            button = "Stop agent"
            message = "The agent process exits; its conversation is kept and can be resumed from History."
        }
    }

    /// Asked before Force stop, a declared agent's too.
    public static let forceTitle = "Force stop this agent?"
    public static let forceButton = "Force stop"
    public static let forceMessage =
        "It didn't exit when stopped. Force stop ends its process now; what it was doing is lost. Its conversation is kept and resumes with your next prompt."
}

/// A chat's Stop control at `now`, as the kit words it: Stop, then
/// "Stopping 0:07" with no action while its agent runs on after the Stop,
/// then Force stop. Phase `stop` is worded by `StopWording`. Filled from the
/// kit's shapes (`Spans.stop`), asking it nothing as the clock ticks.
public func stopControl(_ topic: Topic?, now: Date = Date()) -> KitStopControl {
    Spans.stop(topic?.stoppingMs, now: now)
}
