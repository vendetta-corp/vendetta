import Foundation
import VendettaKit

#if DEBUG

// MARK: A new agent's start, as fixtures/kit/fast_create.json scripts it

/// What `agents create` and `agents retry` play in the mock. `VENDETTA_START` (or
/// `-UITestStart NAME`) picks the scenario; `VENDETTA_START_SCALE` stretches or
/// shrinks its times (tests set `MockSocket.startScale`):
///   ready      launching, waiting, a trust dialog in its terminal, waiting, then ready (the default)
///   starting   launching until the owner gives up: after 20 s it says it is slow
///   needs_you  stays on the trust dialog
///   failed     exits before it takes input, with Retry; Retry plays `retried`
///   unknown    fails as a launch whose outcome is unknown, with Retry
/// A manager's start is launching, then ready once briefed.
extension MockSocket {
    struct StartStep {
        var after: Double
        var phase: String
        var reason: String? = nil
        var retry = false
    }

    /// The first message's trust dialog, and why a start failed, as the fixture words them.
    static let trustReason = "Claude asks whether to trust this folder."
    static let exitedReason = "The agent exited before it took input."
    static let unknownReason = "Vendetta could not tell whether the agent started. Check its terminal before you retry."

    /// Each new chat's start, by chat, while it starts.
    nonisolated(unsafe) static var starts: [String: JSON] = [:]
    /// Each new chat's state, by chat, from its start on.
    nonisolated(unsafe) static var startStates: [String: String] = [:]
    /// Each new chat's first message as the server keeps it.
    nonisolated(unsafe) static var firstMessages: [String: JSON] = [:]
    /// The sandbox a new chat waits for, or runs in, on a host.
    nonisolated(unsafe) static var startSandboxes: [String: JSON] = [:]
    /// Each new chat's run of its start: a retry or delete ends the steps of the run before.
    nonisolated(unsafe) static var startRuns: [String: Int] = [:]
    /// Tests pick the scenario and its pace without launch arguments.
    nonisolated(unsafe) static var startScenario: String?
    nonisolated(unsafe) static var startScale: Double?

    static var scenario: String {
        if let startScenario { return startScenario }
        let arguments = ProcessInfo.processInfo.arguments
        if let index = arguments.firstIndex(of: "-UITestStart"), index + 1 < arguments.count { return arguments[index + 1] }
        return ProcessInfo.processInfo.environment["VENDETTA_START"] ?? "ready"
    }

    static var scale: Double {
        startScale ?? Double(ProcessInfo.processInfo.environment["VENDETTA_START_SCALE"] ?? "") ?? 1
    }

    /// The steps after `launching`, the last `ready` unless the start stops short.
    static func steps(_ name: String, manager: Bool) -> [StartStep] {
        if manager { return [StartStep(after: 3, phase: "ready")] }
        switch name {
        case "starting": return []
        case "sandbox_failed": return [StartStep(after: 1, phase: "failed", reason: "Its sandbox wasn't made: \(MockHosts.lab) doesn't answer.", retry: true)]
        case "needs_you":
            return [StartStep(after: 2, phase: "waiting"), StartStep(after: 4, phase: "needs_you", reason: trustReason)]
        case "failed":
            return [StartStep(after: 2, phase: "waiting"), StartStep(after: 4, phase: "failed", reason: exitedReason, retry: true)]
        case "unknown": return [StartStep(after: 4, phase: "failed", reason: unknownReason, retry: true)]
        case "retried": return [StartStep(after: 2, phase: "waiting"), StartStep(after: 4, phase: "ready")]
        default:
            return [
                StartStep(after: 2, phase: "waiting"), StartStep(after: 6, phase: "needs_you", reason: trustReason),
                StartStep(after: 15, phase: "waiting"), StartStep(after: 20, phase: "ready"),
            ]
        }
    }

    static func nowMs() -> Double { (Date().timeIntervalSince1970 * 1000).rounded() }

    /// What an attachment sent is kept as: its upload, or a blob of its kind and name.
    static func blob(of attachment: JSON, id: String) -> JSON {
        if let upload = attachment["upload"].string, let blob = uploads.blob(upload, attachment) { return blob }
        return [
            "id": .string(id), "mime": attachment["mime"], "size": 1, "duration": attachment["duration"], "file_name": attachment["file_name"],
        ]
    }

    /// A new chat as the snapshot lists it: its state and start.
    static func startFields(_ id: String, into topic: inout [String: JSON]) {
        if let state = startStates[id] { topic["state"] = .string(state) }
        if let start = starts[id] { topic["start"] = start }
        if let sandbox = startSandboxes[id] { topic["sandbox"] = sandbox }
    }

    /// The chat's first message, shown at once as the owner's with `receipt: waiting`:
    /// the caption, its photos and files, or the voice note with its transcript.
    func firstMessage(_ id: String, manager: Bool, args: JSON) -> JSON? {
        // A manager's request shows with what it carries; alone, it is in the manager's brief.
        let prompt = args[manager ? "task" : "prompt"].string ?? ""
        let attachments = args["attachments"].array ?? []
        guard !manager && !prompt.isEmpty || !attachments.isEmpty else { return nil }
        let message = next()
        var value: [String: JSON] = [
            "id": .string(message), "topic": .string(id), "from": "owner", "ts": .number(Self.nowMs()), "kind": "text",
            "format": "plain", "text": .string(prompt), "receipt": "waiting",
        ]
        if !attachments.isEmpty {
            value["blobs"] = .array(attachments.enumerated().map { index, attachment in
                Self.blob(of: attachment, id: "b\(message)x\(index)")
            })
            let kind = attachments.first?["kind"].string
            value["kind"] = attachments.count > 1
                ? "album" : kind == "voice" ? "voice" : kind == "photo" ? "image" : kind == "video" ? "video" : "document"
            if kind == "voice" {
                value["transcript"] = "Please check why the scheduler retries twice"
                value["same"] = ["owner:Please check why the scheduler retries twice"]
            }
        }
        return .object(value)
    }

    /// Starts a new chat's start: launching, its first message waiting, then the scenario's steps.
    func beginStart(_ id: String, manager: Bool, args: JSON) {
        Self.starts[id] = ["phase": "launching", "since_ms": .number(Self.nowMs()), "manager": .bool(manager)]
        Self.startStates[id] = "starting"
        // One on a host waits for its sandbox first.
        let made = (args["place"].string ?? "").split(separator: "@").map(String.init)
        if made.count == 2, let name = made[0].split(separator: "/").last.map({ JSON.string(String($0)) }) {
            let host = made[1]
            let reason = JSON.string("\(host) is pulling the sandbox's image, 2.1 of 3.4 GB")
            Self.starts[id] = ["phase": "sandbox", "since_ms": .number(Self.nowMs()), "reason": reason]
            Self.startSandboxes[id] = ["name": name, "state": "starting", "host": .string(host), "reason": reason]
        }
        if let first = firstMessage(id, manager: manager, args: args) { Self.firstMessages[id] = first }
    }

    /// Plays a start's steps, each after its time from now.
    func playStart(_ id: String, _ steps: [StartStep]) {
        let run = (Self.startRuns[id] ?? 0) + 1
        Self.startRuns[id] = run
        let scale = Self.scale
        for step in steps {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64(step.after * scale * 1_000_000_000))
                guard Self.startRuns[id] == run, !Self.deletedTopics.contains(id) else { return }
                if step.phase == "ready" { self.startReady(id) } else { self.startPhase(id, step) }
            }
        }
    }

    func startPhase(_ id: String, _ step: StartStep) {
        var start: [String: JSON] = ["phase": .string(step.phase), "since_ms": .number(Self.nowMs())]
        if let reason = step.reason { start["reason"] = .string(reason) }
        if step.retry { start["retry"] = true }
        Self.starts[id] = .object(start)
        Self.startStates[id] = step.phase == "failed" ? "exited" : "starting"
        // One that was not made is no place of the chat's.
        if step.phase == "failed" { Self.startSandboxes[id] = nil }
        if let topic = topicJSON(id) { event(["type": "topic", "topic": topic]) }
    }

    /// Ready: the first message accepted and read, the agent running its turn, then
    /// idle with a reply; the queue goes on after that first turn.
    func startReady(_ id: String) {
        let manager = Self.starts[id]?["manager"] == true
        Self.starts[id] = nil
        Self.startStates[id] = manager ? "idle" : "running"
        if case .object(var first)? = Self.firstMessages[id] {
            event(["type": "outcome", "topic": .string(id), "id": first["id"] ?? .null, "outcome": "accepted"])
            first["outcome"] = "accepted"
            first["receipt"] = "read"
            Self.firstMessages[id] = .object(first)
            event(["type": "edit", "message": .object(first)])
        }
        if let topic = topicJSON(id) { event(["type": "topic", "topic": topic]) }
        guard !manager else { return }
        let run = Self.startRuns[id]
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(3 * Self.scale * 1_000_000_000))
            guard Self.startRuns[id] == run, !Self.deletedTopics.contains(id) else { return }
            self.emitMessage(topic: id, from: "agent", text: "On it. I'll start with the failing test and report back.")
            for item in Self.queues.removeValue(forKey: id) ?? [] {
                self.emitMessage(topic: id, from: "owner", text: item["text"]?.string ?? "", extra: ["receipt": "read"])
            }
            self.event(["type": "queue", "topic": .string(id), "items": [], "paused": false])
            Self.startStates[id] = "idle"
            if let topic = self.topicJSON(id) { self.event(["type": "topic", "topic": topic]) }
        }
    }

    /// `agents retry {topic}`: refused unless the start failed with Retry; then it runs again.
    func retryStart(_ frame: JSON) {
        let topic = frame["args"]["topic"].string ?? ""
        guard Self.starts[topic]?["phase"] == "failed", Self.starts[topic]?["retry"] == true else {
            push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                  "message": "Only a failed start can be retried"])
            return
        }
        Self.starts[topic] = ["phase": "launching", "since_ms": .number(Self.nowMs())]
        Self.startStates[topic] = "starting"
        if let changed = topicJSON(topic) { event(["type": "topic", "topic": changed]) }
        push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true,
              "value": ["topic": .string(topic)]])
        playStart(topic, Self.steps("retried", manager: false))
    }

    /// A send to a starting chat is refused: the composer queues instead.
    /// Reading its terminal (`/read`) goes through, as the start may wait on it.
    func refusesWhileStarting(_ frame: JSON) -> Bool {
        guard let topic = frame["topic"].string, Self.starts[topic] != nil, frame["text"].string != "/read" else { return false }
        push(["type": "send_failed", "client_id": frame["client_id"], "reason": "starting",
              "message": "The agent is still starting. Queue it, and it goes after the agent's first turn."])
        return true
    }

    /// A starting agent's terminal: the trust dialog it waits on, else its launch.
    static func startingTerminal(_ topic: String) -> String? {
        guard let start = starts[topic] else { return nil }
        let screen = start["phase"] == "needs_you"
            ? "Do you trust the files in this folder?\n/home/me/projects/shop\n\n❯ 1. Yes, proceed\n  2. No, exit\n\nEnter to confirm · Esc to exit"
            : "$ claude\nStarting…"
        return "Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n" + screen
    }

    /// Deleting a starting chat ends its start; its first message is never sent.
    static func endStart(_ id: String) {
        starts[id] = nil
        startStates[id] = nil
        firstMessages[id] = nil
        startRuns[id] = (startRuns[id] ?? 0) + 1
    }
}

#endif

#if DEBUG

// MARK: Project records, as `agents projects` lists them

/// The mock's project records: Chats, then each project new agents start in,
/// most recently used first. vendetta runs on this host, where it has a
/// worktree, and could clone onto gpu-box; shop starts on gpu-box by default;
/// peak-coach's default, mac-mini, cannot reach its remote. `project_set`
/// changes them and sends `projects` and the group's `group` again.
/// `MUX_CHECKOUTS=1` puts some of vendetta's chats in its worktree.
extension MockSocket {
    struct MockPlace {
        var place: String
        var kind: String?
        var on: String?
        var host: String?
        var besideHosts = false
        var os = "linux"
        var tags: [String] = []
        var checkout: String?
        var clonable = false
        var refused: String?
        var reason: String?

        var json: JSON {
            var object: [String: JSON] = [
                "place": .string(place), "os": .string(os), "tags": .array(tags.map(JSON.string)), "clonable": .bool(clonable),
            ]
            if let kind { object["kind"] = .string(kind) }
            if let on { object["on"] = .string(on) }
            if let host { object["host"] = .string(host) }
            if besideHosts { object["beside_hosts"] = true }
            if let checkout { object["checkout"] = .string(checkout) }
            if let refused { object["refused"] = .string(refused) }
            if let reason { object["reason"] = .string(reason) }
            return .object(object)
        }
    }

    struct MockRecord {
        var id: String
        var name: String
        var color: Int
        var defaultPlace = "host"
        var places: [MockPlace]
        var checkouts: [(path: String, name: String)]
    }

    /// Groups renamed with their record, by group id.
    nonisolated(unsafe) static var groupNames: [String: String] = [:]
    /// `MUX_CREATE_FAILS=N`: the first N creates are refused.
    nonisolated(unsafe) static var createsFailing = Int(ProcessInfo.processInfo.environment["MUX_CREATE_FAILS"] ?? "") ?? 0
    /// `MUX_PROJECTS_FAIL=N`: the first N projects reads are refused.
    nonisolated(unsafe) static var projectsFailing = Int(ProcessInfo.processInfo.environment["MUX_PROJECTS_FAIL"] ?? "") ?? 0
    nonisolated(unsafe) static var projectReads = 0

    static let worktree = (path: "/home/me/projects/vendetta-wt/places", name: "places")
    /// Chats in vendetta's worktree under `MUX_CHECKOUTS=1`.
    static let inWorktree: Set<String> = ["t-crowded", "t-question", "t-starting"]

    /// Every project record, made on first use from the settings then (`MockFleet.on`,
    /// `MUX_FLEET_PLACES`); `resetRecords` makes them again for the next test in the process.
    static var records: [MockRecord] {
        get {
            if let held = heldRecords { return held }
            let made = madeRecords()
            heldRecords = made
            return made
        }
        set { heldRecords = newValue }
    }
    nonisolated(unsafe) private static var heldRecords: [MockRecord]?
    static func resetRecords() { heldRecords = nil }

    private static func madeRecords() -> [MockRecord] {
        if MockHosts.on { return MockHosts.records() }
        let gpu = MockPlace(place: "gpu-box", tags: ["gpu", "big"], clonable: true)
        let mac = MockPlace(
            place: "mac-mini", os: "macos", refused: "project_unreachable",
            reason: "forge.example does not answer from mac-mini")
        let chatsFolder = "/home/me/.local/share/vendetta/chats"
        var list = [
            // Through the mock coordinator (MUX_FLEET), Chats lists its workers and a sandbox on one.
            MockFleet.on
                ? MockRecord(
                    id: "chats", name: Kit.constants.chats, color: 0, defaultPlace: "desk",
                    places: [
                        MockPlace(place: "desk", checkout: chatsFolder), MockPlace(place: "vm"), MockPlace(place: "vm/build", kind: "sandbox", on: "vm", checkout: chatsFolder),
                        MockPlace(place: "mac", os: "macos", refused: "place_unknown"),
                    ], checkouts: [])
                : MockRecord(
                    id: "chats", name: Kit.constants.chats, color: 0,
                    places: [MockPlace(place: "host", checkout: chatsFolder)], checkouts: [])
        ]
        for (index, session) in sessions.enumerated() {
            var record = MockRecord(
                id: "git:https://forge.example/me/\(session.name)", name: session.name, color: (index * 5 + 2) % 12,
                places: [MockPlace(place: "host", checkout: session.cwd), gpu, mac],
                checkouts: [(session.cwd, (session.cwd as NSString).lastPathComponent)])
            switch session.name {
            case "vendetta": record.checkouts.append(worktree)
            case "shop":
                record.defaultPlace = "gpu-box"
                record.places = [gpu, MockPlace(place: "host", checkout: session.cwd), mac]
            case "peak-coach":
                record.defaultPlace = "mac-mini"
                record.places = [mac, MockPlace(place: "host", checkout: session.cwd), gpu]
            default: break
            }
            // MUX_FLEET_PLACES=1: the fleet's other workers, as a worker linked to a coordinator
            // lists them: mac, with no checkout, clones there first; edge is not linked now;
            // and the project's own sandbox, not made yet.
            if ProcessInfo.processInfo.environment["MUX_FLEET_PLACES"] == "1" {
                record.places += [
                    MockPlace(place: "mac", kind: "host", os: "macos", clonable: true),
                    MockPlace(
                        place: "edge", kind: "host", refused: "worker_unreachable",
                        reason: "Not linked to the coordinator now"),
                    MockPlace(place: session.name, kind: "sandbox", clonable: true),
                ]
            }
            // MUX_VM_REFUSES=1: worker vm is a place of every project, which starts nothing there.
            if ProcessInfo.processInfo.environment["MUX_VM_REFUSES"] == "1" {
                record.places.append(
                    MockPlace(
                        place: "vm", kind: "host", os: "macos", refused: "project_unreachable",
                        reason: "forge.example does not answer from vm"))
            }
            list.append(record)
        }
        return list
    }

    /// The record a group is, by its name.
    static func record(named name: String) -> MockRecord? { records.first { $0.name == name } }

    /// A chat's checkout, as the plugin gives it: its project's folder on
    /// main, or for some of vendetta's under `MUX_CHECKOUTS=1` its worktree on
    /// its own branch; the agent's folder is the checkout's, one deeper in.
    static func checkout(_ id: String, group: String) -> JSON? {
        let names = ["g-mux": "vendetta", "g-shop": "shop", "g-coach": "peak-coach"]
        guard let name = names[group], let record = record(named: name), let home = record.checkouts.first else { return nil }
        let checkouts = ProcessInfo.processInfo.environment["MUX_CHECKOUTS"] == "1"
        let checkout = checkouts && name == "vendetta" && inWorktree.contains(id) ? worktree : home
        // The worktree has its own branch out; every other checkout main.
        let branch = checkout.path == worktree.path ? worktree.name : "main"
        return [
            "place": "host", "path": .string(checkout.path), "name": .string(checkout.name), "branch": .string(branch),
            // One works deeper in, so a narrow row cuts its folder.
            "cwd": .string(ProjectPlace.shortPath(checkout.path + (id == "t-starting" && checkout.path == worktree.path ? "/crates/chat-router/src" : ""))),
        ]
    }

    static var projectChoices: JSON {
        [
            "projects": .array(records.map { record in
                [
                    "id": .string(record.id), "name": .string(record.name),
                    "color": .number(Double(projectColors[record.name].map(Int.init) ?? record.color)),
                    "default_place": .string(record.defaultPlace), "chats": .bool(record.id == "chats"), "agents": 0,
                    "places": .array(record.places.map(\.json)),
                    "checkouts": .array(record.checkouts.map {
                        ["place": "host", "path": .string($0.path), "name": .string($0.name), "gone": false]
                    }),
                ]
            })
        ]
    }

    /// `agents project_set`: each field given, as the worker checks it.
    func projectSet(_ args: JSON) -> (ok: Bool, message: String?, renamed: (from: String, to: String)?) {
        guard let index = Self.records.firstIndex(where: { $0.id == args["id"].string }) else {
            return (false, "project_unknown: no project has that id", nil)
        }
        var record = Self.records[index]
        let old = record.name
        if let name = args["name"].string {
            guard !Self.records.contains(where: { $0.name == name && $0.id != record.id }) else {
                return (false, "A project is already named \(name)", nil)
            }
            record.name = name
        }
        if let color = args["color"].number { record.color = Int(color) }
        if let place = args["default_place"].string {
            guard let at = record.places.firstIndex(where: { $0.place == place }) else {
                return (false, "place_unknown: no place is named \(place)", nil)
            }
            // The default leads the places.
            let chosen = record.places.remove(at: at)
            record.places.insert(chosen, at: 0)
            record.defaultPlace = place
        }
        Self.records[index] = record
        return (true, nil, old == record.name ? nil : (old, record.name))
    }
}

#endif
