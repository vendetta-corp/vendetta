import Foundation

// People, container projects, and shares between the people on one computer
// (docs/app-protocol.md, "People", "Container projects", "Shares").

// MARK: Roles

/// What this person may do in a chat: their own, or one another person shares.
public struct ChatAccess: Equatable, Sendable {
    /// Who shares it and how; nil for this person's own chat.
    public var shared: WireSharedFrom?

    public init(_ shared: WireSharedFrom?) {
        self.shared = shared
    }

    public var own: Bool { shared == nil }
    public var viewer: Bool { shared?.role == .viewer }
    /// The sharer's Muxscope answers; a shared chat it does not takes no input.
    public var reachable: Bool { shared.map { $0.state == .linked } ?? true }

    /// Prompts, images, page sends, answers, interrupts, slash commands, `/photo`,
    /// and resuming the conversation: the owner's, and a reachable Collaborator's.
    public var drives: Bool { own || (shared?.role == .collaborator && reachable) }
    /// Stop, delete, rename, keep, a picture, teams, approvals, and sharing it on:
    /// the owner's alone.
    public var manages: Bool { own }
    /// Muting a shared chat silences only this person's alerts, so anyone may.
    public var mutes: Bool { true }

    /// Why there is no composer, in place of it; nil when there is one.
    public var composerNote: String? {
        guard let shared else { return nil }
        if shared.state != .linked { return "\(shared.by)'s Muxscope is not reachable. What shows is the last it sent." }
        if shared.role == .viewer { return "\(shared.by) shares this chat with you to view. Only they and Collaborators can prompt it." }
        return nil
    }
}

extension WireShareRole {
    public var label: String {
        switch self {
        case .viewer: "Viewer"
        case .collaborator: "Collaborator"
        }
    }

    /// What the role lets the person do, for the share sheet.
    public var summary: String {
        switch self {
        case .viewer: "Reads chats, replies, progress, images, and pages."
        case .collaborator: "Also prompts, answers, interrupts, and starts agents."
        }
    }
}

extension WireShareKind {
    public var label: String {
        switch self {
        case .chat: "Chat"
        case .project: "Project"
        }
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
        "Shared by \(by), \(role.label)" + (stateNote.map { ", \($0)" } ?? "")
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

    /// The owner may share it: a chat of a container project that is their own,
    /// never the Master.
    public var shareable: Bool { shared == nil && machine != nil && !master }
}

/// Said in place of Share for a host project or chat.
public let onlyContainersShare = "Only container projects can be shared."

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
    /// failed, or done, and the rest waiting.
    public var progress: [JobStep] {
        let at = steps.firstIndex(of: step) ?? (state == .done ? steps.count - 1 : 0)
        return steps.enumerated().map { index, name in
            let status: JobStep.Status
            if index < at || state == .done {
                status = .done
            } else if index == at {
                status = state == .failed ? .failed : .running
            } else {
                status = .waiting
            }
            return JobStep(id: name, title: Self.stepTitle(name), status: status)
        }
    }

    /// A step's name in words: `image` is "Build the image".
    public static func stepTitle(_ step: String) -> String {
        switch step {
        case "config": "Write the configuration"
        case "image": "Build the image"
        case "clone": "Clone the repository"
        case "create": "Create the machine"
        case "restart_enabled": "Start it after a reboot"
        case "login", "claude": "Connect Claude"
        case "ready": "Ready"
        case "record": "Record them"
        case "groups": "Add them to groups"
        case "home": "Prepare their home"
        case "subids": "Give them container IDs"
        case "copy": "Copy Muxscope"
        case "claude_socket": "Connect them to Claude"
        case "worker": "Start their worker"
        case "container": "Remove the container"
        case "user": "Create the user"
        case "install": "Install Muxscope"
        case "setup": "Set up Muxscope"
        case "service", "services": "Start the worker"
        case "linger": "Keep it running"
        case "serve", "tailscale": "Serve the web client"
        case "pair": "Make a pairing code"
        case "stop": "Stop the machine"
        case "remove": "Remove"
        case "volumes": "Delete the volumes"
        case "shares": "End the shares"
        case "update": "Update"
        case "restart": "Restart"
        default:
            step.replacingOccurrences(of: "_", with: " ").prefix(1).uppercased()
                + step.replacingOccurrences(of: "_", with: " ").dropFirst()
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

    public static func list(_ value: JSON) -> [WireInstance] {
        ChatState.each(value["instances"], WireInstance.self)
    }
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

/// A plan the owner confirms, as `remove_plan` gives it: the lines to show,
/// then the plan sent back unchanged.
public struct RemovalPlan: Equatable, Sendable {
    public var plan: String
    public var lines: [String]

    public init?(_ value: JSON) {
        guard let plan = value["plan"].string else { return nil }
        self.plan = plan
        lines = (value["lines"].array ?? []).compactMap(\.string)
    }

    public init(plan: String, lines: [String]) {
        self.plan = plan
        self.lines = lines
    }
}

/// What removing a person takes away, said plainly before the plan's lines.
public func removalWarning(_ displayName: String) -> String {
    "\(displayName)'s home goes: their conversations, chats, paired devices, and their container projects with their clones."
}

// MARK: Container projects

extension WireContainerState {
    public var label: String {
        switch self {
        case .running: "Running"
        case .stopped: "Stopped"
        case .unreachable: "Not reachable"
        case .unavailable: "Runtime unavailable"
        case .absent: "Not made yet"
        }
    }
}

extension WireContainerProject {
    public static func list(_ value: JSON) -> [WireContainerProject] {
        ChatState.each(value["projects"], WireContainerProject.self)
    }

    /// What the machine panel offers in its state.
    public var canStart: Bool { state == .stopped || state == .absent }
    public var canStop: Bool { state == .running || state == .unreachable }
    public var canFetch: Bool { state == .running || state == .stopped }

    public var originLabel: String {
        switch origin {
        case .existing: "From \(repo)"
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

    /// The project's name, as its job will name it.
    public var name: String {
        switch self {
        case .existing(let folder): URL(fileURLWithPath: folder).lastPathComponent
        case .new(let name): name
        case .clone(let url, let name): name ?? Self.cloneName(url)
        }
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
    case removePersonPlan(name: String)
    case removePerson(plan: String)
    case rename(name: String, displayName: String)
    case projects(instance: String?)
    case createProject(instance: String?, from: ProjectSource, makeGit: Bool)
    /// `start`, `stop`, `recreate`, `fetch`, or `update` of a machine.
    case machine(String, instance: String?, name: String)
    case removeProjectPlan(instance: String?, name: String, purge: Bool)
    case removeProject(instance: String?, plan: String, force: Bool)
    case shares
    case shareProject(project: String, person: String, role: WireShareRole)
    case shareChat(topic: String, person: String, role: WireShareRole)
    case setRole(id: String, role: WireShareRole)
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
        case .removeProjectPlan(let instance, let name, let purge):
            return frame("projects", "remove_plan", at(instance, ["name": .string(name), "purge": .bool(purge)]))
        case .removeProject(let instance, let plan, let force):
            var args = at(instance, ["plan": .string(plan)])
            if force { args["force"] = true }
            return frame("projects", "remove", args)
        case .shares: return frame("shares", "list")
        case .shareProject(let project, let person, let role):
            return frame(
                "shares", "share",
                ["kind": "project", "project": .string(project), "person": .string(person), "role": .string(role.rawValue)])
        case .shareChat(let topic, let person, let role):
            return frame(
                "shares", "share", ["kind": "chat", "topic": .string(topic), "person": .string(person), "role": .string(role.rawValue)])
        case .setRole(let id, let role): return frame("shares", "set_role", ["id": .string(id), "role": .string(role.rawValue)])
        case .unshare(let id): return frame("shares", "unshare", ["id": .string(id)])
        case .leave(let id): return frame("shares", "leave", ["id": .string(id)])
        case .claudeLogin: return ["type": "claude_login"]
        }
    }

    /// Slow requests wait longer for their reply; jobs report the rest.
    public var timeout: Double {
        switch self {
        case .pair, .removePersonPlan, .removeProjectPlan, .instances, .projects: 30
        case .machine: 120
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

    /// The shares this person gave of a project, project shares and its chats' alike.
    public func given(project: String) -> [WireShare] { given.filter { $0.project == project } }
    /// The shares of one chat: its own, and its project's.
    public func given(topic: String, project: String?) -> [WireShare] {
        given.filter { $0.topic == topic || ($0.kind == .project && project != nil && $0.project == project) }
    }

    /// The received share that shows a chat or group here.
    public func received(topic: String?, group: String?) -> WireReceivedShare? {
        received.first { ($0.kind == .chat && topic != nil && $0.topic == topic) }
            ?? received.first { $0.kind == .project && group != nil && $0.group == group }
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
            case "working": "Working"
            case "pending": "Pending"
            case "failing": "Failing"
            case "unreachable": "Not reachable"
            case "own": "Own login"
            default: state.prefix(1).uppercased() + state.dropFirst()
            }
        }

        public var trouble: Bool { ["refused", "error", "failing", "unreachable"].contains(state) }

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
        } else if let present = value["present"].bool {
            // The status as first written down, before the proxy.
            self.present = present
            expiresMs = value["expires_ms"].number.map { Int64($0) }
        }
        unavailable = value["plugin"].string == "unavailable" || value["enabled"].bool == false
        targets = (value["targets"].array ?? []).compactMap { target in
            guard let state = target["state"].string else { return nil }
            if let id = target["id"].string {
                return Target(
                    id: id, kind: target["kind"].string ?? "machine", instance: target["instance"].string,
                    machine: target["machine"].string, state: state,
                    lastUsedMs: target["last_used_ms"].number.map { Int64($0) },
                    requests: Int(target["requests"].number ?? 0), inputTokens: Int(target["input_tokens"].number ?? 0),
                    outputTokens: Int(target["output_tokens"].number ?? 0), error: target["error"].string)
            }
            guard let name = target["target"].string else { return nil }
            let parts = name.split(separator: "/", maxSplits: 1).map(String.init)
            return Target(
                id: name, kind: parts.count == 2 ? "machine" : "instance", instance: parts.first,
                machine: parts.count == 2 ? parts[1] : nil, state: state, lastUsedMs: target["as_of_ms"].number.map { Int64($0) },
                requests: 0, inputTokens: 0, outputTokens: 0, error: target["detail"].string)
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
