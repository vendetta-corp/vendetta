import Foundation

// People, container projects, and shares between the people on one computer
// (docs/app-protocol.md, "People", "Container projects", "Shares").

// MARK: Access

/// What this person may do in a chat: their own, or one of a project another
/// person shares, in full but for what stays the sharer's.
public struct ChatAccess: Equatable, Sendable {
    /// Who shares it; nil for this person's own chat.
    public var shared: WireSharedFrom?

    public init(_ shared: WireSharedFrom?) {
        self.shared = shared
    }

    public var own: Bool { shared == nil }
    /// The sharer's Muxscope answers; a shared chat it does not takes no input.
    public var reachable: Bool { shared.map { $0.state == .linked } ?? true }

    /// Prompts, images, page sends, answers, interrupts, slash commands, `/photo`,
    /// and resuming the conversation: anyone's while the sharer answers.
    public var drives: Bool { reachable }
    /// Stop, delete, rename, keep, a picture, teams, and approvals: the sharer's.
    public var manages: Bool { own }

    /// Why there is no composer, in place of it; nil when there is one.
    public var composerNote: String? {
        shared.flatMap { sharingComposerNote(by: $0.by, linked: $0.state == .linked) }
    }
}

extension WireSharedFrom {
    /// "Shared by Georgi".
    public var label: String { "Shared by \(by)" }
    /// "Georgi's Muxscope is not reachable", while it is not.
    public var stateNote: String? { sharingStateNote(by: by, linked: state == .linked) }
    public var accessibilityLabel: String { sharingAccessibility(by: by, linked: state == .linked) }
}

/// "Shared with Ana", "Shared with Ana and Ben", "Shared with Ana, Ben, and 2 others".
public func sharedWith(_ shares: [WireShareTo]) -> String? {
    nameSharedWith(names: shares.map(\.name))
}

extension Topic {
    public var access: ChatAccess { ChatAccess(shared) }
}

extension ProjectGroup {
    /// The owner may share it: a container project of their own.
    public var shareable: Bool { machine != nil && sharedBy == nil }
}

/// Said in place of Share for a host project.
public let onlyContainersShare = "Only container projects can be shared."

/// What a share gives, for the share sheet.
public let shareSummary = "They see every chat of this project, now and later, and can prompt, answer, interrupt, resume, and start agents in it. Stopping, deleting, and the machine stay yours."

// MARK: Jobs

/// One step of a job as the app lists it.
public struct JobStep: Equatable, Sendable, Identifiable {
    public enum Status: Equatable, Sendable {
        case done, running, failed, waiting
    }

    public var id: String
    public var title: String
    public var status: Status
}

extension WireJob {
    /// Each step in order: done before the current one, the current one running,
    /// failed, or done, and the rest waiting. A running job with no step yet is
    /// starting: every step waits.
    public var progress: [JobStep] {
        let read = sharingJobSteps(steps: steps, labels: labels ?? [], step: step, state: state.rawValue)
        return zip(steps, read).map { name, step in
            let status: JobStep.Status =
                switch step.status {
                case "done": .done
                case "running": .running
                case "failed": .failed
                default: .waiting
                }
            return JobStep(id: name, title: step.title, status: status)
        }
    }

    /// What the job does, as its row says: "Adding Ana", "Creating groceries".
    public var title: String { sharingJobTitle(kind: kind.rawValue, target: target) }

    public var running: Bool { state == .running }

    /// The step it is on in words, as the server says it, or "Starting" before the first.
    public var stepText: String { step_label ?? "Starting" }
}

/// The jobs as the server last sent them, newest first.
public struct Jobs: Equatable, Sendable {
    public var all: [WireJob] = []

    public init(_ jobs: [WireJob] = []) {
        all = jobs.sorted { $0.started_ms > $1.started_ms }
    }

    public init(json: JSON) {
        self.init(ChatState.each(json["jobs"], WireJob.self))
    }

    public subscript(id: String) -> WireJob? { all.first { $0.id == id } }

    /// The newest job of a kind for a target, such as the project being made.
    public func latest(_ kind: WireJobKind, target: String, instance: String? = nil) -> WireJob? {
        all.first { $0.kind == kind && $0.target == target && (instance == nil || $0.instance == instance) }
    }

    public var running: [WireJob] { all.filter(\.running) }
}

/// The job a request started: its ID, from `{job: ID}` or `{job: {id, …}}`.
public func startedJob(_ value: JSON) -> String? {
    value["job"].string ?? value["job"]["id"].string ?? value["id"].string
}

// MARK: People

/// `people` `list`: whom a share can name, this person included.
public struct People: Equatable, Sendable {
    public var all: [WirePerson] = []

    public init(_ people: [WirePerson] = []) {
        all = people
    }

    public init(json: JSON) {
        self.init(ChatState.each(json["people"], WirePerson.self))
    }

    public var me: WirePerson? { all.first(where: \.me) }
    /// Everyone a share can name: not this person.
    public var others: [WirePerson] { all.filter { !$0.me } }

    /// A person's display name by their name on this computer, else the name itself.
    public func displayName(_ name: String?) -> String? {
        guard let name else { return nil }
        return all.first { $0.name == name }?.display_name ?? name
    }
}

extension WirePeerState {
    public var label: String { sharingPeerStateLabel(state: rawValue) }
}

extension WireInstance {
    /// Up when the worker runs and the admin's link to it answers.
    public var up: Bool { worker_running && link == .linked }

    /// The row's second line: up or down, current or behind, and state when incomplete.
    public var status: String {
        sharingInstanceStatus(workerRunning: worker_running, linked: link == .linked, current: current, state: state)
    }

    /// The instances, each with only the providers this app can read: one a
    /// newer worker sends malformed is left out, not the person with it.
    public static func list(_ value: JSON) -> [WireInstance] {
        let readable: [JSON] = (value["instances"].array ?? []).map { instance in
            guard case .object(var fields) = instance, let providers = fields["providers"]?.array else { return instance }
            fields["providers"] = .array(providers.compactMap(WireProvider.readable))
            return .object(fields)
        }
        return ChatState.each(.array(readable), WireInstance.self)
    }

    /// The name `machines_shared`'s requests take in place of a person's.
    public static let machines = "_machines"

    /// The providers with rows: drawn as a section of their own, not a switch or a line.
    public var itemProviders: [WireProvider] { providers.filter { $0.items != nil } }
}

extension WireInstancesResult {
    /// The `instances` answer, read row by row: a person or provider (or a
    /// provider's item) this app cannot read is left out, never the rest;
    /// `machines_shared` is nil without it or when it cannot be read.
    public static func read(_ value: JSON) -> WireInstancesResult {
        WireInstancesResult(instances: WireInstance.list(value), machines_shared: WireProvider.read(value["machines_shared"]))
    }
}

extension WireInstanceAddress {
    /// Its tailnet name waits for a tailnet admin's approval.
    public var waiting: Bool { state == "waiting" }

    /// The plugin's sentence, led by what to do while it waits.
    public var shown: String { sharingAddressShown(state: state, note: note) }
}

/// A display name the worker takes: 1 to 40 characters, with no newline,
/// quote, or control character. Nil when it is fine.
public func displayNameProblem(_ name: String) -> String? {
    nameDisplayProblem(name: name)
}

/// A person's name on this computer, as `muxscope instance add` takes it: lowercase
/// letters, digits, `-` and `_`, starting with a letter, at most 31, never `root`. Nil when fine.
public func instanceNameProblem(_ name: String) -> String? {
    nameInstanceProblem(name: name)
}

/// Whether a name typed for a new person is someone's already: a name
/// or a display name of a person or an instance, ignoring case.
public func personNameTaken(_ typed: String, people: [WirePerson], instances: [WireInstance]) -> Bool {
    sharingNameTaken(
        typed: typed, taken: people.flatMap { [$0.name, $0.display_name] } + instances.flatMap { [$0.name, $0.display_name] })
}

/// What Add Person says of a name someone has already.
public let personNameTakenProblem = "Someone is already called that."

/// A plan the owner confirms, as `remove_plan` gives it: the lines to show,
/// then the plan sent back unchanged.
public struct RemovalPlan: Equatable, Sendable {
    public var plan: String
    public var lines: [String]
    /// What would be lost, said plainly before Remove; also among `lines`.
    public var warnings: [String] = []
    /// A container project's own folder, and whether keeping it is the
    /// person's choice (a folder they brought).
    public var folder: String?
    public var folderOptional = false
    public var deleteFolder = false

    public init?(_ value: JSON) {
        guard let plan = value["plan"].string else { return nil }
        self.plan = plan
        lines = (value["lines"].array ?? []).compactMap(\.string)
        warnings = (value["warnings"].array ?? []).compactMap(\.string)
        folder = value["folder"].string
        folderOptional = value["folder_optional"].bool == true
        deleteFolder = value["delete_folder"].bool == true
    }

    public init(plan: String, lines: [String]) {
        self.plan = plan
        self.lines = lines
    }

    /// The lines that are not warnings, which show apart.
    public var plainLines: [String] { lines.filter { !warnings.contains($0) } }
}


// MARK: Container projects

extension WireContainerState {
    public var label: String { machineStateLabel(state: rawValue) }
}

/// A start or stop the machine panel asked for, until the machine's listed
/// state shows it done.
public enum MachineChange: Equatable, Sendable {
    case starting, stopping

    var name: String { self == .starting ? "starting" : "stopping" }

    public var label: String { machineChangeLabel(change: name) }

    /// Whether the listed state shows it done. A machine being stopped reads
    /// unreachable first, as its link ends: still stopping.
    public func settled(_ state: WireContainerState) -> Bool { machineChangeSettled(change: name, state: state.rawValue) }
}

extension WireContainerProject {
    public static func list(_ value: JSON) -> [WireContainerProject] {
        ChatState.each(value["projects"], WireContainerProject.self)
    }

    /// The state the machine panel shows: a change it asked for until it
    /// settles, else the listed state, never the link's own error.
    public func shownState(_ change: MachineChange?) -> String { machineShownState(state: state.rawValue, change: change?.name) }

    /// The error worth showing beside the state: none while a change settles,
    /// and none for a link that merely ended, which the state already says.
    public func shownError(_ change: MachineChange?) -> String? {
        machineShownError(state: state.rawValue, error: error, change: change?.name)
    }

    /// What the machine panel offers in its state.
    /// One never finished has no machine to start: it is finished instead.
    public var canStart: Bool { machineOffers(state: state.rawValue).start }
    public var canStop: Bool { machineOffers(state: state.rawValue).stop }
    public var canFetch: Bool { machineOffers(state: state.rawValue).fetch }

    public var originLabel: String { machineOriginLabel(origin: origin.rawValue) }
}

/// Where a new container project comes from.
public enum ProjectSource: Equatable, Sendable {
    /// One of the person's folders ("Run in a container").
    case existing(String)
    /// An empty repository in `~/projects/NAME`.
    case new(String)
    /// A clone of a URL, named after it unless `name` says.
    case clone(String, name: String?)

    public var json: JSON {
        switch self {
        case .existing(let folder): ["existing": .string(folder)]
        case .new(let name): ["new": .string(name)]
        case .clone(let url, let name):
            name.map { ["clone": .string(url), "name": .string($0)] } ?? ["clone": .string(url)]
        }
    }

    /// The project's name as typed, or its folder's or URL's.
    public var typed: String {
        switch self {
        case .existing(let folder): machineFolderName(path: folder)
        case .new(let name): name
        case .clone(let url, let name): name ?? Self.cloneName(url)
        }
    }

    /// The project's name, as its job will name it: what was typed, folded as
    /// the worker folds it; nil when nothing usable is left.
    public var name: String? { Self.machineName(typed) }

    /// The machine name a typed project name becomes, as the worker folds it
    /// (`muxscope_protocol::machine_name`): lowercase ASCII letters, digits,
    /// `_`, `.`, and `-` kept; every run of anything else, spaces included, one
    /// `-`; trimmed of separators at either end; at most 63. Nil when nothing
    /// usable is left. `fixtures/machine-names.json` holds the shared cases.
    public static func machineName(_ typed: String) -> String? {
        nameMachine(typed: typed)
    }

    /// `https://host/me/groceries.git` is `groceries`.
    public static func cloneName(_ url: String) -> String {
        nameClone(url: url)
    }
}

// MARK: Requests

/// One `people`, `projects`, `shares`, or `claude_login` request's fields,
/// without its `request` ID.
public enum SharingRequest: Equatable, Sendable {
    case people
    case instances
    case addPerson(name: String, displayName: String?)
    case pair(name: String)
    case update(name: String?)
    /// Turns a provider the admin gives on or off for a person: a job.
    case shareProvider(name: String, provider: String, on: Bool)
    /// One row of a provider (a skill or MCP server) on or off for a person,
    /// or `WireInstance.machines`, at once; `reload` reloads their sessions too.
    case shareItem(name: String, provider: String, item: String, on: Bool, reload: Bool)
    /// One row for everyone: current and future people.
    case shareItemEveryone(provider: String, item: String, on: Bool)
    /// A person's sessions that predate what is shared reload, each once idle.
    case reload(name: String)
    case removePersonPlan(name: String)
    case removePerson(plan: String)
    case rename(name: String, displayName: String)
    case projects(instance: String?)
    case createProject(instance: String?, from: ProjectSource, makeGit: Bool)
    /// `start`, `stop`, `fetch`, or `update` of a machine.
    case machine(String, instance: String?, name: String)
    /// Recreates a machine, stopping it first when it runs: asked only once the person confirmed that.
    case recreate(instance: String?, name: String)
    /// Finishes creating a recorded project that has no machine, from its own record.
    case finish(instance: String?, name: String)
    /// The container, its volumes and clone, and its folder when Muxscope made it;
    /// one the person brought only with `deleteFolder`.
    case removeProjectPlan(instance: String?, name: String, deleteFolder: Bool)
    /// As confirmed: the plan is the consent, what would be lost included.
    case removeProject(instance: String?, plan: String)
    case shares
    /// Every job now: asked on each connection, since missed events are not replayed.
    case jobs
    case share(project: String, person: String)
    case unshare(id: String)
    case leave(id: String)
    case claudeLogin

    public var fields: [String: JSON] {
        func frame(_ type: String, _ action: String, _ args: [String: JSON] = [:]) -> [String: JSON] {
            var fields: [String: JSON] = ["type": .string(type), "action": .string(action)]
            if !args.isEmpty { fields["args"] = .object(args) }
            return fields
        }
        func at(_ instance: String?, _ args: [String: JSON]) -> [String: JSON] {
            var args = args
            if let instance { args["instance"] = .string(instance) }
            return args
        }
        switch self {
        case .people: return frame("people", "list")
        case .instances: return frame("people", "instances")
        case .addPerson(let name, let displayName):
            var args: [String: JSON] = ["name": .string(name)]
            if let displayName { args["display_name"] = .string(displayName) }
            return frame("people", "add", args)
        case .pair(let name): return frame("people", "pair", ["name": .string(name)])
        case .update(let name): return frame("people", "update", name.map { ["name": .string($0)] } ?? [:])
        case .shareProvider(let name, let provider, let on):
            return frame("people", "share", ["name": .string(name), "provider": .string(provider), "on": .bool(on)])
        case .shareItem(let name, let provider, let item, let on, let reload):
            var args: [String: JSON] = ["name": .string(name), "provider": .string(provider), "item": .string(item), "on": .bool(on)]
            if reload { args["reload"] = true }
            return frame("people", "share", args)
        case .shareItemEveryone(let provider, let item, let on):
            return frame("people", "share", ["provider": .string(provider), "item": .string(item), "everyone": true, "on": .bool(on)])
        case .reload(let name): return frame("people", "reload", ["name": .string(name)])
        case .removePersonPlan(let name): return frame("people", "remove_plan", ["name": .string(name)])
        case .removePerson(let plan): return frame("people", "remove", ["plan": .string(plan)])
        case .rename(let name, let displayName):
            return frame("people", "rename", ["name": .string(name), "display_name": .string(displayName)])
        case .projects(let instance): return frame("projects", "list", at(instance, [:]))
        case .createProject(let instance, let from, let makeGit):
            var args = at(instance, ["from": from.json])
            if makeGit { args["make_git"] = true }
            return frame("projects", "create", args)
        case .machine(let action, let instance, let name): return frame("projects", action, at(instance, ["name": .string(name)]))
        case .recreate(let instance, let name): return frame("projects", "recreate", at(instance, ["name": .string(name), "stop": true]))
        case .finish(let instance, let name): return frame("projects", "finish", at(instance, ["name": .string(name)]))
        case .removeProjectPlan(let instance, let name, let deleteFolder):
            var args = at(instance, ["name": .string(name)])
            if deleteFolder { args["delete_folder"] = true }
            return frame("projects", "remove_plan", args)
        case .removeProject(let instance, let plan):
            return frame("projects", "remove", at(instance, ["plan": .string(plan)]))
        case .shares: return frame("shares", "list")
        case .jobs: return frame("jobs", "list")
        case .share(let project, let person):
            return frame("shares", "share", ["project": .string(project), "person": .string(person)])
        case .unshare(let id): return frame("shares", "unshare", ["id": .string(id)])
        case .leave(let id): return frame("shares", "leave", ["id": .string(id)])
        case .claudeLogin: return ["type": "claude_login"]
        }
    }

    /// Slow requests wait longer for their reply; jobs report the rest.
    public var timeout: Double {
        switch self {
        case .pair, .removePersonPlan, .removeProjectPlan, .instances, .projects: 30
        case .machine, .recreate, .finish: 120
        default: 45
        }
    }
}

extension WireShares {
    public static let none = WireShares(given: [], received: [])

    public init(json: JSON) {
        self.init(
            given: ChatState.each(json["given"], WireShare.self), received: ChatState.each(json["received"], WireReceivedShare.self))
    }

    /// Whom this person shares a project with.
    public func given(project: String) -> [WireShare] { given.filter { $0.project == project } }

    /// The share that shows a group here.
    public func received(group: String?) -> WireReceivedShare? {
        guard let group else { return nil }
        return received.first { $0.group == group }
    }
}

// MARK: Claude login

/// How the admin's Claude login reaches machines and instances: the proxy's
/// status (CONTRACT-proxy.md, "Status"), never a token.
public struct ClaudeLogin: Equatable, Sendable {
    public struct Target: Equatable, Sendable, Identifiable {
        public var id: String
        /// `machine` or `instance`.
        public var kind: String
        /// The person whose it is; nil for the admin's own machines.
        public var instance: String?
        public var machine: String?
        public var state: String
        public var lastUsedMs: Int64?
        public var requests: Int
        public var inputTokens: Int
        public var outputTokens: Int
        public var error: String?

        /// "groceries", "Ana", or "Ana · garden", with people's display names.
        public func title(_ people: People) -> String {
            loginTargetTitle(id: id, person: instance.flatMap { people.displayName($0) }, machine: machine)
        }

        public var stateLabel: String { loginStateLabel(state: state) }

        public var trouble: Bool { state == "refused" || state == "error" }

        /// "42 requests · 120k in · 8k out", when it was used.
        public var usage: String? { loginUsage(requests: Int64(requests), input: Int64(inputTokens), output: Int64(outputTokens)) }
    }

    /// Whether the admin's login is there; nil when the proxy is not running.
    public var present: Bool?
    public var expiresMs: Int64?
    public var refreshedMs: Int64?
    /// `ok`, `running`, `failed`, or nil when it never ran.
    public var refresh: String?
    /// The proxy is not running.
    public var unavailable: Bool
    public var targets: [Target]

    public init?(_ value: JSON) {
        guard case .object = value else { return nil }
        let source = value["source"]
        if case .object = source {
            present = source["present"].bool
            expiresMs = source["expires_ms"].number.map { Int64($0) }
            refreshedMs = source["refreshed_ms"].number.map { Int64($0) }
            refresh = source["refresh"].string
        }
        unavailable = value["plugin"].string == "unavailable"
        targets = (value["targets"].array ?? []).compactMap { target in
            guard let state = target["state"].string, let id = target["id"].string else { return nil }
            return Target(
                id: id, kind: target["kind"].string ?? "machine", instance: target["instance"].string,
                machine: target["machine"].string, state: state,
                lastUsedMs: target["last_used_ms"].number.map { Int64($0) },
                requests: Int(target["requests"].number ?? 0), inputTokens: Int(target["input_tokens"].number ?? 0),
                outputTokens: Int(target["output_tokens"].number ?? 0), error: target["error"].string)
        }
    }

    /// The source's line: "Expires in 3h 20m · refreshed 2h ago", or what is wrong.
    public func sourceLine(now: Date = Date()) -> String {
        loginSourceLine(
            unavailable: unavailable, present: present, expiresMs: expiresMs, refreshedMs: refreshedMs, refresh: refresh,
            nowMs: Int64(now.timeIntervalSince1970 * 1000))
    }
}

/// A failed job in plain words, for Simple mode: what went wrong, without the
/// step's command and output (which stay behind Details).
public func plainJobFailure(kind: WireJobKind, error: String?) -> String {
    sharingPlainJobFailure(kind: kind.rawValue, error: error)
}

/// Simple mode's confirmation of updating a machine (a recreate on the new image).
public struct MachineUpdateConfirm: Equatable, Sendable {
    public var title: String
    public var message: String
    public var button: String

    public init(project: String, running: Bool) {
        let confirm = machineUpdateConfirm(project: project, running: running)
        (title, message, button) = (confirm.title, confirm.message, confirm.button)
    }
}
