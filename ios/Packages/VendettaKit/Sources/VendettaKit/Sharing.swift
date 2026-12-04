import Foundation

// People, sandbox projects, and shares between the people on one host
// (docs/app-protocol.md, "People", "Sandbox projects", "Shares").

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
    /// The sharer's Vendetta answers; a shared chat it does not takes no input.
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
    /// "Georgi's Vendetta is not reachable", while it is not.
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
    /// The owner may share it: a sandbox project of their own.
    public var shareable: Bool { sandbox != nil && sharedBy == nil }
}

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

    /// What its kind does to its target: "Adding Ana", "Creating groceries".
    public var kindTitle: String { sharingJobTitle(kind: kind.rawValue, target: target) }

    public var running: Bool { state == .running }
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

    /// A job's row: its own title ("Turning Claude on for Ana"), else what its kind does.
    public func title(_ job: WireJob) -> String { job.title.flatMap { $0.isEmpty ? nil : $0 } ?? job.kindTitle }

    public subscript(id: String) -> WireJob? { all.first { $0.id == id } }

    /// The newest job of a kind for a target, such as the project being made.
    public func latest(_ kind: WireJobKind, target: String, person: String? = nil) -> WireJob? {
        all.first { $0.kind == kind && $0.target == target && (person == nil || $0.person == person) }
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

    /// A person's display name by their name on this host, else the name itself.
    public func displayName(_ name: String?) -> String? {
        guard let name else { return nil }
        return all.first { $0.name == name }?.display_name ?? name
    }
}

extension WirePeerState {
    public var label: String { sharingPeerStateLabel(state: rawValue) }
}

/// A display name the worker takes: 1 to 40 characters, with no newline,
/// quote, or control character. Nil when it is fine.
public func displayNameProblem(_ name: String) -> String? {
    nameDisplayProblem(name: name)
}

/// A person's name on this host, as `vendetta people add` takes it: lowercase
/// letters, digits, `-` and `_`, starting with a letter, at most 31, never `root`. Nil when fine.
public func personNameProblem(_ name: String) -> String? {
    nameInstanceProblem(name: name)
}

/// Whether a name typed for a new person is someone's already: any of `taken`
/// (names and display names), ignoring case.
public func personNameTaken(_ typed: String, taken: [String]) -> Bool {
    sharingNameTaken(typed: typed, taken: taken)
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
    /// A sandbox project's own folder, and whether keeping it is the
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


// MARK: Sandbox projects

extension WireSandboxProjectState {
    public var label: String { sandboxStateLabel(state: rawValue) }
}

/// A start or stop the sandbox panel asked for, until the sandbox's listed
/// state shows it done.
public enum SandboxChange: Equatable, Sendable {
    case starting, stopping

    var name: String { self == .starting ? "starting" : "stopping" }

    public var label: String { sandboxChangeLabel(change: name) }

    /// Whether the listed state shows it done. A sandbox being stopped reads
    /// unreachable first, as its link ends: still stopping.
    public func settled(_ state: WireSandboxProjectState) -> Bool { sandboxChangeSettled(change: name, state: state.rawValue) }
}

extension WireSandboxProject {
    public static func list(_ value: JSON) -> [WireSandboxProject] {
        ChatState.each(value["projects"], WireSandboxProject.self)
    }

    /// The state the sandbox panel shows: a change it asked for until it
    /// settles, else the listed state, never the link's own error.
    public func shownState(_ change: SandboxChange?) -> String { sandboxShownState(state: state.rawValue, change: change?.name) }

    /// The error worth showing beside the state: none while a change settles,
    /// and none for a link that merely ended, which the state already says.
    public func shownError(_ change: SandboxChange?) -> String? {
        sandboxShownError(state: state.rawValue, error: error, change: change?.name)
    }

    /// What the sandbox panel offers in its state.
    /// One never finished has no sandbox to start: it is finished instead.
    public var canStart: Bool { sandboxOffers(state: state.rawValue).start }
    public var canStop: Bool { sandboxOffers(state: state.rawValue).stop }
    public var canFetch: Bool { sandboxOffers(state: state.rawValue).fetch }

    public var originLabel: String { sandboxOriginLabel(origin: origin.rawValue) }

    /// Being made again on a new image: listed `updating`, or a recreate of it
    /// still running, whatever the list read meanwhile (the sandbox gone
    /// for a moment, or the runtime slow to answer). `person` is whose it is,
    /// nil for one's own.
    public func updating(jobs: Jobs, person: String?) -> Bool {
        state == .updating
            || jobs.all.contains { $0.kind == .sandboxRecreate && $0.running && $0.target == name && $0.person == person }
    }

    /// Where it runs, in words: "lab" for an SSH host, nil for this host.
    public var hostLabel: String? { host.flatMap { $0.isEmpty ? nil : $0 } }
}

extension WireSandboxHost {
    /// The hosts a new sandbox project can run on, from `projects` `list`.
    public static func list(_ value: JSON) -> [WireSandboxHost] {
        ChatState.each(value["hosts"], WireSandboxHost.self)
    }
}

/// Where a new sandbox project comes from.
public enum ProjectSource: Equatable, Sendable {
    /// One of the person's folders ("Run in a sandbox").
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
        case .existing(let folder): sandboxFolderName(path: folder)
        case .new(let name): name
        case .clone(let url, let name): name ?? Self.cloneName(url)
        }
    }

    /// The project's name, as its job will name it: what was typed, folded as
    /// the worker folds it; nil when nothing usable is left.
    public var name: String? { Self.sandboxName(typed) }

    /// The sandbox name a typed project name becomes, as the worker folds it
    /// (`vendetta_protocol::sandbox_name`): lowercase ASCII letters, digits,
    /// `_`, `.`, and `-` kept; every run of anything else, spaces included, one
    /// `-`; trimmed of separators at either end; at most 63. Nil when nothing
    /// usable is left. `fixtures/sandbox-names.json` holds the shared cases.
    public static func sandboxName(_ typed: String) -> String? {
        nameSandbox(typed: typed)
    }

    /// `https://host/me/groceries.git` is `groceries`.
    public static func cloneName(_ url: String) -> String {
        nameClone(url: url)
    }
}

// MARK: Requests

/// One `people`, `projects`, `shares`, or `jobs` request's fields,
/// without its `request` ID.
public enum SharingRequest: Equatable, Sendable {
    case people
    /// `people_overview`: People, each person, and each project's sharing.
    case overview
    case addPerson(name: String, displayName: String?)
    /// A fresh pairing code with the address, QR text, and invite.
    case connect(name: String)
    /// Their own Master, on or off: a job.
    case master(name: String, on: Bool)
    case update(name: String?)
    case removePersonPlan(name: String)
    case removePerson(plan: String)
    case rename(name: String, displayName: String)
    case projects(person: String?)
    /// `host` one of `projects` `list`'s hosts; nil for this host.
    /// `runtime` one `runtimes` lists (nil: `[sandboxes] runtime`); `size` a VM runtime's, each omitted `[vms]`'s.
    case createProject(person: String?, from: ProjectSource, makeGit: Bool, host: String? = nil, runtime: String? = nil, size: VmSize? = nil)
    /// What a new sandbox project can run on here: `sandbox_runtimes`.
    case runtimes
    /// `start`, `stop`, `fetch`, or `update` of a sandbox.
    case sandbox(String, person: String?, name: String)
    /// Recreates a sandbox, stopping it first when it runs: asked only once the person confirmed that.
    case recreate(person: String?, name: String)
    /// Finishes creating a recorded project that has no sandbox, from its own record.
    case finish(person: String?, name: String)
    /// The sandbox, its volumes and clone, and its folder when Vendetta made it;
    /// one the person brought only with `deleteFolder`.
    case removeProjectPlan(person: String?, name: String, deleteFolder: Bool)
    /// As confirmed: the plan is the consent, what would be lost included.
    case removeProject(person: String?, plan: String)
    case shares
    /// Every job now: asked on each connection, since missed events are not replayed.
    case jobs
    /// Another fleet worker's jobs, by its name.
    case jobsAt(String)
    /// The host kinds the worker `at` (nil: the one the app is relayed through) can make.
    case hostOptions(at: String?)
    /// The hosts the worker `at` made.
    case hostList(at: String?)
    case hostCreate(name: String, kind: String, size: VmSize, tags: [String], at: String?)
    /// `start`, `stop`, `update`, or `destroy` of a made host: a job on its worker.
    case host(String, name: String, at: String?)
    case share(project: String, person: String)
    case unshare(id: String)
    case leave(id: String)
    /// One entry of the sharing store on or off: `to` is `everyone`, `person:NAME`,
    /// `project:NAME`, or `project:PERSON/NAME`.
    case sharingSet(to: String, what: String, on: Bool)
    /// Where `to`'s Claude login comes from (`to` as for `sharingSet`, or `host`):
    /// a source, or nil for the worker's default.
    case sharingLogin(to: String, source: WireLoginSource?)
    /// What a picker offers: `skill`, `mcp`, or `vault`, as resolved for `to`.
    case sharingSources(kind: String, to: String)
    /// Single password items by title.
    case sharingSearch(query: String, to: String)

    public var fields: [String: JSON] {
        func frame(_ type: String, _ action: String, _ args: [String: JSON] = [:]) -> [String: JSON] {
            var fields: [String: JSON] = ["type": .string(type), "action": .string(action)]
            if !args.isEmpty { fields["args"] = .object(args) }
            return fields
        }
        func at(_ person: String?, _ args: [String: JSON]) -> [String: JSON] {
            var args = args
            if let person { args["person"] = .string(person) }
            return args
        }
        switch self {
        case .people: return frame("people", "list")
        case .overview: return frame("people", "overview")
        case .connect(let name): return frame("people", "connect", ["name": .string(name)])
        case .master(let name, let on): return frame("people", "master", ["name": .string(name), "on": .bool(on)])
        case .sharingSet(let to, let what, let on):
            return frame("sharing", "set", ["to": .string(to), "what": .string(what), "on": .bool(on)])
        case .sharingLogin(let to, let source):
            return frame("sharing", "login", ["to": .string(to), "login": .string(source?.rawValue ?? "default")])
        case .sharingSources(let kind, let to): return frame("sharing", "sources", ["kind": .string(kind), "to": .string(to)])
        case .sharingSearch(let query, let to): return frame("sharing", "search", ["query": .string(query), "to": .string(to)])
        case .addPerson(let name, let displayName):
            var args: [String: JSON] = ["name": .string(name)]
            if let displayName { args["display_name"] = .string(displayName) }
            return frame("people", "add", args)
        case .update(let name): return frame("people", "update", name.map { ["name": .string($0)] } ?? [:])
        case .removePersonPlan(let name): return frame("people", "remove_plan", ["name": .string(name)])
        case .removePerson(let plan): return frame("people", "remove", ["plan": .string(plan)])
        case .rename(let name, let displayName):
            return frame("people", "rename", ["name": .string(name), "display_name": .string(displayName)])
        case .projects(let person): return frame("projects", "list", at(person, [:]))
        case .createProject(let person, let from, let makeGit, let host, let runtime, let size):
            var args = at(person, ["from": from.json])
            if makeGit { args["make_git"] = true }
            if let host { args["host"] = .string(host) }
            if let runtime { args["runtime"] = .string(runtime) }
            if let size, !size.isEmpty { args["size"] = size.json }
            return frame("projects", "create", args)
        case .runtimes: return frame("projects", "runtimes")
        case .sandbox(let action, let person, let name): return frame("projects", action, at(person, ["name": .string(name)]))
        case .recreate(let person, let name): return frame("projects", "recreate", at(person, ["name": .string(name), "stop": true]))
        case .finish(let person, let name): return frame("projects", "finish", at(person, ["name": .string(name)]))
        case .removeProjectPlan(let person, let name, let deleteFolder):
            var args = at(person, ["name": .string(name)])
            if deleteFolder { args["delete_folder"] = true }
            return frame("projects", "remove_plan", args)
        case .removeProject(let person, let plan):
            return frame("projects", "remove", at(person, ["plan": .string(plan)]))
        case .shares: return frame("shares", "list")
        case .jobs: return frame("jobs", "list")
        case .jobsAt(let worker): return frame("jobs", "list", ["at": .string(worker)])
        case .hostOptions(let worker): return frame("hosts", "options", worker.map { ["at": .string($0)] } ?? [:])
        case .hostList(let worker): return frame("hosts", "list", worker.map { ["at": .string($0)] } ?? [:])
        case .hostCreate(let name, let kind, let size, let tags, let worker):
            var args: [String: JSON] = ["name": .string(name), "kind": .string(kind)]
            if !size.isEmpty { args["size"] = size.json }
            if !tags.isEmpty { args["tags"] = .array(tags.map(JSON.string)) }
            if let worker { args["at"] = .string(worker) }
            return frame("hosts", "create", args)
        case .host(let action, let name, let worker):
            var args: [String: JSON] = ["name": .string(name)]
            if let worker { args["at"] = .string(worker) }
            return frame("hosts", action, args)
        case .share(let project, let person):
            return frame("shares", "share", ["project": .string(project), "person": .string(person)])
        case .unshare(let id): return frame("shares", "unshare", ["id": .string(id)])
        case .leave(let id): return frame("shares", "leave", ["id": .string(id)])
        }
    }

    /// Slow requests wait longer for their reply; jobs report the rest.
    public var timeout: Double {
        switch self {
        case .connect, .removePersonPlan, .removeProjectPlan, .projects: 30
        case .sandbox, .recreate, .finish: 120
        // Another worker's answer comes through the coordinator, which gives it a minute.
        case .hostOptions, .hostList, .hostCreate, .host, .jobsAt: 75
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

/// A failed job in plain words, for Simple mode: what went wrong, without the
/// step's command and output (which stay behind Details).
public func plainJobFailure(kind: WireJobKind, error: String?) -> String {
    sharingPlainJobFailure(kind: kind.rawValue, error: error)
}

/// Simple mode's confirmation of updating a sandbox (a recreate on the new image).
public struct SandboxUpdateConfirm: Equatable, Sendable {
    public var title: String
    public var message: String
    public var button: String

    public init(project: String, running: Bool) {
        let confirm = sandboxUpdateConfirm(project: project, running: running)
        (title, message, button) = (confirm.title, confirm.message, confirm.button)
    }
}
