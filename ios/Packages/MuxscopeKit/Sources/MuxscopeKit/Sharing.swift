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
        guard let shared, shared.state != .linked else { return nil }
        return "\(shared.by)'s Muxscope is not reachable. What shows is the last it sent."
    }
}

extension WireSharedFrom {
    /// "Shared by Georgi".
    public var label: String { "Shared by \(by)" }
    /// "Georgi's Muxscope is not reachable", while it is not.
    public var stateNote: String? {
        switch state {
        case .linked: nil
        case .unreachable, .squatted: "\(by)'s Muxscope is not reachable"
        }
    }
    public var accessibilityLabel: String {
        "Shared by \(by)" + (stateNote.map { ", \($0)" } ?? "")
    }
}

/// "Shared with Ana", "Shared with Ana and Ben", "Shared with Ana, Ben, and 2 others".
public func sharedWith(_ shares: [WireShareTo]) -> String? {
    var names: [String] = []
    for share in shares where !names.contains(share.name) { names.append(share.name) }
    switch names.count {
    case 0: return nil
    case 1: return "Shared with \(names[0])"
    case 2: return "Shared with \(names[0]) and \(names[1])"
    case 3: return "Shared with \(names[0]), \(names[1]), and \(names[2])"
    default: return "Shared with \(names[0]), \(names[1]), and \(names.count - 2) others"
    }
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
        let at = step.flatMap { steps.firstIndex(of: $0) } ?? (state == .done ? steps.count - 1 : step == nil && state == .running ? -1 : 0)
        return steps.enumerated().map { index, name in
            let status: JobStep.Status
            if index < at || state == .done {
                status = .done
            } else if index == at {
                status = state == .failed ? .failed : .running
            } else {
                status = .waiting
            }
            return JobStep(id: name, title: Self.stepTitle(name, kind: kind), status: status)
        }
    }

    /// A step's name in words, as its job means it: `image` is "Build the
    /// image", `restart` "Start it after a reboot" in a new project and
    /// "Restart their worker" in an update. The worker's step names are in
    /// src/admin and src/machines/container.rs.
    public static func stepTitle(_ step: String, kind: WireJobKind? = nil) -> String {
        let removing = kind == .instanceRemove || kind == .projectRemove
        switch step {
        // A container project made or recreated.
        case "config": return "Write the configuration"
        case "image": return "Build the image"
        case "clone": return "Clone the repository"
        case "claude": return "Connect Claude"
        case "create": return "Create the machine"
        case "recreate": return "Recreate the machine"
        case "restart": return kind == .instanceUpdate ? "Restart their worker" : "Start it after a reboot"
        case "ready": return "Ready"
        // A person added, updated, or removed.
        case "record": return "Record them"
        case "removing": return "Mark them as leaving"
        case "user": return removing ? "Remove the user" : "Create the user"
        case "groups": return "Add them to groups"
        case "home": return removing ? "Delete their home" : "Prepare their home"
        case "subids": return removing ? "Take back container IDs" : "Give them container IDs"
        case "linger": return removing ? "Stop keeping them running" : "Keep them running"
        case "copy": return "Copy Muxscope"
        case "setup": return "Set up Muxscope"
        case "worker": return "Start their worker"
        case "serve": return removing ? "Stop serving the web client" : "Serve the web client"
        case "installed": return "Installed"
        case "processes": return "End their processes"
        case "mounts": return "Unmount their folders"
        case "files": return "Remove their files"
        case "claude_socket": return removing ? "Remove their Claude socket" : "Connect them to Claude"
        // A container project removed.
        case "shares": return "End the shares"
        case "container": return "Remove the container"
        case "volumes": return "Delete the volumes"
        case "forget": return kind == .projectRemove ? "Forget the project" : "Forget them"
        default:
            let words = step.replacingOccurrences(of: "_", with: " ")
            return words.prefix(1).uppercased() + words.dropFirst()
        }
    }

    /// What the job does, as its row says: "Adding Ana", "Creating groceries".
    public var title: String {
        switch kind {
        case .instanceAdd: "Adding \(target)"
        case .instanceUpdate: target.isEmpty ? "Updating everyone" : "Updating \(target)"
        case .instanceRemove: "Removing \(target)"
        case .projectCreate: "Creating \(target)"
        case .projectRemove: "Removing \(target)"
        case .machineRecreate: "Recreating \(target)"
        }
    }

    public var running: Bool { state == .running }

    /// The step it is on in words, or "Starting" before the first.
    public var stepText: String { step.map { Self.stepTitle($0, kind: kind) } ?? "Starting" }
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
    /// Everyone a share can name: not this person, nor a name another user squats.
    public var others: [WirePerson] { all.filter { !$0.me && $0.state != .squatted } }

    /// A person's display name by their Linux name, else the name itself.
    public func displayName(_ name: String?) -> String? {
        guard let name else { return nil }
        return all.first { $0.name == name }?.display_name ?? name
    }
}

extension WirePeerState {
    public var label: String {
        switch self {
        case .linked: "Linked"
        case .unreachable: "Not reachable"
        case .squatted: "Another user holds its socket"
        }
    }
}

extension WireInstance {
    /// Up when the worker runs and the admin's link to it answers.
    public var up: Bool { worker_running && link == .linked }

    /// The row's second line: up or down, current or behind, and state when incomplete.
    public var status: String {
        var parts: [String] = [up ? "Up" : worker_running ? "Not reachable" : "Worker down"]
        parts.append(current ? "Current" : "Update available")
        if state != "ready" { parts.append(state) }
        return parts.joined(separator: " · ")
    }

    /// The instances, each with only the capabilities this app knows: one a
    /// newer worker gives is left out, not the person with it.
    public static func list(_ value: JSON) -> [WireInstance] {
        let known: [JSON] = (value["instances"].array ?? []).map { instance in
            guard case .object(var fields) = instance, let capabilities = fields["capabilities"]?.array else { return instance }
            fields["capabilities"] = .array(capabilities.filter { $0["name"].string.flatMap(WireCapabilityName.init(rawValue:)) != nil })
            return .object(fields)
        }
        return ChatState.each(.array(known), WireInstance.self)
    }
}

// MARK: Capabilities

extension WireCapabilityName {
    /// The switch's label.
    public var label: String {
        switch self {
        case .claude: "Claude"
        case .git: "Git"
        case .voice: "Voice"
        }
    }

    /// What it gives them, beneath the label in the Advanced UI.
    public var detail: String {
        switch self {
        case .claude: "Your Claude login, through the Claude proxy"
        case .git: "Your git login for your git hosts"
        case .voice: "Your transcription and narration"
        }
    }
}

extension WireInstanceCapability {
    /// The quiet line beside the switch: why it does not work yet, if it does not.
    public var hint: String? {
        if !available { return "Not set up on your side" }
        if !applied { return "Pending update" }
        return nil
    }
}

/// A share job this device started: what it turns on or off, for whom.
public struct CapabilityShare: Equatable, Hashable, Sendable {
    public var instance: String
    public var capability: WireCapabilityName
    public var on: Bool

    public init(instance: String, capability: WireCapabilityName, on: Bool) {
        self.instance = instance
        self.capability = capability
        self.on = on
    }

    public var request: SharingRequest { .shareCapability(name: instance, capability: capability, on: on) }

    /// The job's row: "Turning Voice off for Ana".
    public func title(_ displayName: String) -> String {
        "Turning \(capability.label) \(on ? "on" : "off") for \(displayName)"
    }
}

/// The People screen's capability switches while one is being switched: the
/// value asked for while its request is out or its job runs; once the job
/// ended, the registry's, as `instances` last said, never a guess.
public struct CapabilitySwitches: Equatable, Sendable {
    public struct Key: Hashable, Sendable {
        public var instance: String
        public var capability: WireCapabilityName

        public init(_ instance: String, _ capability: WireCapabilityName) {
            self.instance = instance
            self.capability = capability
        }
    }

    /// One switch's change: the value asked for and, once started, its job.
    public struct Pending: Equatable, Sendable {
        public var on: Bool
        public var job: String?
    }

    /// What one switch shows.
    public struct Shown: Equatable, Sendable {
        public var on: Bool
        /// Being changed: the switch waits, with a spinner.
        public var busy: Bool
    }

    public private(set) var pending: [Key: Pending] = [:]
    /// Share jobs started here, by job ID: their row's title and Retry.
    public private(set) var started: [String: CapabilityShare] = [:]
    /// The latest refusal for a person, shown under their switches until the next switch.
    public private(set) var refusals: [String: String] = [:]

    public init() {}

    /// A switch was flipped and its request sent.
    public mutating func asked(_ share: CapabilityShare) {
        pending[Key(share.instance, share.capability)] = Pending(on: share.on)
        refusals[share.instance] = nil
    }

    /// The request was answered with its job.
    public mutating func began(_ share: CapabilityShare, job: String) {
        pending[Key(share.instance, share.capability)] = Pending(on: share.on, job: job)
        started[job] = share
    }

    /// Refused or uncertain: nothing to follow, the switch shows the registry.
    public mutating func refused(_ share: CapabilityShare, _ message: String) {
        pending[Key(share.instance, share.capability)] = nil
        refusals[share.instance] = message
    }

    /// `instances` was read again: switches whose job has ended show it now.
    public mutating func reread(jobs: Jobs) {
        pending = pending.filter { _, change in
            guard let job = change.job, let found = jobs[job] else { return true }
            return found.running
        }
    }

    public func shown(_ capability: WireInstanceCapability, instance: String, jobs: Jobs) -> Shown {
        guard let change = pending[Key(instance, capability.name)] else { return Shown(on: capability.on, busy: false) }
        // Out, or running (or not yet in the jobs list): the value asked for.
        guard let job = change.job, let found = jobs[job], !found.running else { return Shown(on: change.on, busy: true) }
        // Ended, `instances` not yet read again: the registry as last read.
        return Shown(on: capability.on, busy: true)
    }
}

extension WireInstanceAddress {
    /// Its tailnet name waits for a tailnet admin's approval.
    public var waiting: Bool { state == "waiting" }

    /// The plugin's sentence, led by what to do while it waits.
    public var shown: String { waiting ? "Waiting for approval. \(note)" : note }
}

/// A display name the worker takes: 1 to 40 characters, with no newline,
/// quote, or control character. Nil when it is fine.
public func displayNameProblem(_ name: String) -> String? {
    let trimmed = name.trimmingCharacters(in: .whitespaces)
    if trimmed.isEmpty { return "Give a name." }
    if trimmed.count > 40 { return "At most 40 characters." }
    if trimmed.unicodeScalars.contains(where: { $0 == "\"" || $0.properties.generalCategory == .control || $0 == "\n" }) {
        return "No quotes or line breaks."
    }
    return nil
}

/// An instance's Linux name, as `muxscope instance add` takes it: lowercase
/// letters, digits, `-` and `_`, starting with a letter, at most 32. Nil when fine.
public func instanceNameProblem(_ name: String) -> String? {
    if name.isEmpty { return "Give a name." }
    if name.count > 32 { return "At most 32 characters." }
    guard let first = name.unicodeScalars.first, ("a"..."z").contains(first) else { return "Start with a lowercase letter." }
    let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyz0123456789-_")
    if !name.unicodeScalars.allSatisfy(allowed.contains) { return "Lowercase letters, digits, - and _ only." }
    return nil
}

/// Whether a name typed for a new person is someone's already: a Linux name
/// or a display name of a person or an instance, ignoring case.
public func personNameTaken(_ typed: String, people: [WirePerson], instances: [WireInstance]) -> Bool {
    let name = typed.trimmingCharacters(in: .whitespaces)
    guard !name.isEmpty else { return false }
    let taken = people.flatMap { [$0.name, $0.display_name] } + instances.flatMap { [$0.name, $0.display_name] }
    return taken.contains { $0.compare(name, options: [.caseInsensitive, .diacriticInsensitive]) == .orderedSame }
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
    public var label: String {
        switch self {
        case .running: "Running"
        case .stopped: "Stopped"
        case .unreachable: "Not reachable"
        case .unavailable: "Unavailable"
        case .absent: "Not finished"
        }
    }
}

/// A start or stop the machine panel asked for, until the machine's listed
/// state shows it done.
public enum MachineChange: Equatable, Sendable {
    case starting, stopping

    public var label: String {
        switch self {
        case .starting: "Starting…"
        case .stopping: "Stopping…"
        }
    }

    /// Whether the listed state shows it done. A machine being stopped reads
    /// unreachable first, as its link ends: still stopping.
    public func settled(_ state: WireContainerState) -> Bool {
        switch self {
        case .starting: state == .running || state == .unavailable
        case .stopping: state == .stopped || state == .absent || state == .unavailable
        }
    }
}

extension WireContainerProject {
    public static func list(_ value: JSON) -> [WireContainerProject] {
        ChatState.each(value["projects"], WireContainerProject.self)
    }

    /// The state the machine panel shows: a change it asked for until it
    /// settles, else the listed state, never the link's own error.
    public func shownState(_ change: MachineChange?) -> String {
        if let change, !change.settled(state) { return change.label }
        return state.label
    }

    /// The error worth showing beside the state: none while a change settles,
    /// and none for a link that merely ended, which the state already says.
    public func shownError(_ change: MachineChange?) -> String? {
        guard let error, !error.isEmpty, change.map({ $0.settled(state) }) ?? true else { return nil }
        if state == .unreachable && error.localizedCaseInsensitiveContains("channel closed") { return nil }
        return error
    }

    /// What the machine panel offers in its state.
    /// One never finished has no machine to start: it is finished instead.
    public var canStart: Bool { state == .stopped }
    public var canStop: Bool { state == .running || state == .unreachable }
    public var canFetch: Bool { state == .running || state == .stopped }

    public var originLabel: String {
        switch origin {
        case .existing: "Existing folder"
        case .new: "New repository"
        case .clone: "Cloned"
        }
    }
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
        case .existing(let folder): URL(fileURLWithPath: folder).lastPathComponent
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
        let kept = Set("abcdefghijklmnopqrstuvwxyz0123456789_.-".unicodeScalars)
        let separators = Set("_.-".unicodeScalars)
        var folded: [Unicode.Scalar] = []
        // By scalar, as the worker reads chars: "é" decomposed is "e" and a mark.
        for scalar in typed.unicodeScalars {
            let lower = ("A"..."Z").contains(scalar) ? Unicode.Scalar(scalar.value + 32)! : scalar
            if kept.contains(lower) {
                folded.append(lower)
            } else if folded.last != "-" {
                folded.append("-")
            }
        }
        while let first = folded.first, separators.contains(first) { folded.removeFirst() }
        while let last = folded.last, separators.contains(last) { folded.removeLast() }
        folded = Array(folded.prefix(63))
        while let last = folded.last, separators.contains(last) { folded.removeLast() }
        guard let first = folded.first, !separators.contains(first) else { return nil }
        var name = ""
        name.unicodeScalars.append(contentsOf: folded)
        return name
    }

    /// `https://host/me/groceries.git` is `groceries`.
    public static func cloneName(_ url: String) -> String {
        var last = url.trimmingCharacters(in: .whitespaces)
        while last.hasSuffix("/") { last.removeLast() }
        last = String(last.split(whereSeparator: { $0 == "/" || $0 == ":" }).last ?? "")
        if last.hasSuffix(".git") { last.removeLast(4) }
        return last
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
    /// Turns one of the admin's capabilities on or off for a person: a job.
    case shareCapability(name: String, capability: WireCapabilityName, on: Bool)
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
        case .shareCapability(let name, let capability, let on):
            return frame("people", "share", ["name": .string(name), "capability": .string(capability.rawValue), "on": .bool(on)])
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
            let person = instance.flatMap { people.displayName($0) }
            switch (person, machine) {
            case (let person?, let machine?): return "\(person) · \(machine)"
            case (let person?, nil): return person
            case (nil, let machine?): return machine
            case (nil, nil): return id
            }
        }

        public var stateLabel: String {
            switch state {
            case "waiting": "Waiting"
            case "ready": "Ready"
            case "active": "Active"
            case "refused": "Refused a connection"
            case "error": "Error"
            default: state.prefix(1).uppercased() + state.dropFirst()
            }
        }

        public var trouble: Bool { state == "refused" || state == "error" }

        /// "42 requests · 120k in · 8k out", when it was used.
        public var usage: String? {
            guard requests > 0 else { return nil }
            return "\(requests) request\(requests == 1 ? "" : "s") · \(AgentInfo.tokens(inputTokens)) in · \(AgentInfo.tokens(outputTokens)) out"
        }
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
        if unavailable { return "The Claude proxy is not running." }
        guard present == true else { return present == false ? "Not logged in. Run /login in your own Claude." : "Unknown" }
        var parts: [String] = []
        if let expiresMs {
            let left = Double(expiresMs) / 1000 - now.timeIntervalSince1970
            parts.append(left <= 0 ? "Expired" : "Expires in \(AgentInfo.countdown(to: expiresMs, from: now))")
        }
        switch refresh {
        case "running": parts.append("refreshing")
        case "failed": parts.append("refresh failed: run /login in your own Claude")
        default:
            if let refreshedMs, refreshedMs > 0 {
                let ago = Overview.ago(refreshedMs, now: now)
                parts.append(ago == "now" ? "refreshed just now" : "refreshed \(ago) ago")
            }
        }
        return parts.isEmpty ? "Logged in" : parts.joined(separator: " · ")
    }
}

/// A failed job in plain words, for Simple mode: what went wrong, without the
/// step's command and output (which stay behind Details).
public func plainJobFailure(kind: WireJobKind, error: String?) -> String {
    let error = (error ?? "").lowercased()
    switch kind {
    case .projectCreate:
        let unreachable = ["not found", "could not read username", "authentication failed", "403", "401"]
        if unreachable.contains(where: error.contains) { return "That repository wasn't found, or you can't reach it." }
        if error.contains("already exists") { return "A project with that name already exists." }
        if error.contains("no space left") { return "This computer is out of disk space." }
        return "Making the project didn't work."
    default:
        return "That didn't work."
    }
}

/// Simple mode's confirmation of updating a machine (a recreate on the new image).
public struct MachineUpdateConfirm: Equatable, Sendable {
    public var title: String
    public var message: String
    public var button: String

    public init(project: String, running: Bool) {
        title = "Update \(project)?"
        message = (running ? "It stops first, so its agents end. " : "")
            + "It starts again with the new version, keeping its conversations and files."
        button = running ? "Stop and Update" : "Update"
    }
}
