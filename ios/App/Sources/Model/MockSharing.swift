import Foundation
import MuxscopeKit

#if DEBUG

/// The mock's sharing world, as web/mock/sharing.ts has it: this device's person
/// is the admin, Georgi; Ana shares her container project recipes and Boris
/// his trip, his Muxscope out of reach; Georgi shares groceries with Ana and
/// garden with Boris. Shares are whole projects, in full.
/// Off unless `-UITestSharing` (or MUX_SHARING) is given, so the other fixtures
/// stay as they are. More launch arguments (or MUX_NOT_ADMIN, MUX_PEER,
/// MUX_JOB_FAIL, MUX_REVOKE_AFTER, MUX_PROMPT_AFTER), for screens:
///   -UITestNotAdmin               the device's person is not the admin
///   -UITestPeer ana=unreachable   a person's link at launch
///   -UITestJobFail image          the next job fails at that step
///   -UITestRevokeAfter 4          Ana ends the recipes share after 4 seconds
///   -UITestPromptAfter 4          Ana prompts Grocery list after 4 seconds
///   -UITestShareRefuse            flipping a People switch is refused: their Muxscope is out of reach (MUX_SHARE_REFUSE)
///   -UITestNoteAfter 4            Ana writes Georgi a note in Grocery list after 4 seconds (MUX_NOTE_AFTER)
final class MockSharing: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockSharing()

    /// Tests turn the mock's sharing on without a launch argument.
    nonisolated(unsafe) static var testing = false

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestSharing") || ProcessInfo.processInfo.environment["MUX_SHARING"] != nil
    }

    // The worker's own steps (src/instances, src/machines/container.rs).
    static let instanceSteps = ["record", "units", "folder", "worker", "serve", "ready", "image", "master"]
    static let updateSteps = ["image", "units", "folder", "restart", "machines"]
    static let removeSteps = ["removing", "serve", "machines", "worker", "targets", "folder", "forget"]
    static let projectSteps = ["config", "image", "clone", "claude", "create", "restart", "ready"]
    static let projectRemoveSteps = ["shares", "container", "forget"]
    static let stepSeconds = 0.6

    let base = (Date().timeIntervalSince1970 * 1000).rounded()
    let minute = 60_000.0
    var admin = !ProcessInfo.processInfo.arguments.contains("-UITestNotAdmin")
        && ProcessInfo.processInfo.environment["MUX_NOT_ADMIN"] == nil
    var people: [[String: JSON]] = []
    var given: [[String: JSON]] = []
    var received: [[String: JSON]] = []
    var instances: [[String: JSON]] = []
    var projects: [String: [[String: JSON]]] = [:]
    var jobs: [[String: JSON]] = []
    var failStep = MockSharing.option("-UITestJobFail", "MUX_JOB_FAIL")
    var nextJob = 1
    var nextShare = 1
    /// Received chats: their share and sharer.
    var sharedTopics: [String: (share: String, person: String)] = [:]
    /// Received chats' titles, states, and groups, in order.
    var receivedTopics: [(id: String, title: String, state: String, group: String)] = []
    var receivedGroups: [JSON] = []
    var scheduled = false
    /// Container projects removed: their conversations went with them.
    var removedProjects: Set<String> = []
    /// The garden project of Georgi's: its group and chat exist only in this world.
    static let gardenGroup: JSON = ["id": "g-garden", "name": "garden", "machine": ["name": "garden", "state": "stopped"]]

    init() { world() }

    /// A launch argument's value, else the environment's (isim passes only the environment).
    static func option(_ argument: String, _ variable: String) -> String? {
        UITestScenario.argument(argument) ?? ProcessInfo.processInfo.environment[variable]
    }

    func world() {
        people = [
            ["name": "georgi", "display_name": "Georgi", "admin": true, "me": true, "state": "linked"],
            ["name": "ana", "display_name": "Ana", "admin": false, "me": false, "state": "linked"],
            ["name": "boris", "display_name": "Boris", "admin": false, "me": false, "state": "unreachable"],
        ]
        if let peer = MockSharing.option("-UITestPeer", "MUX_PEER"), case let parts = peer.split(separator: "="), parts.count == 2 {
            setLink(String(parts[0]), String(parts[1]))
        }
        given = [
            ["id": "s-groceries", "project": "groceries", "person": "ana", "name": "Ana", "created_ms": .number(base - 50 * minute)],
            ["id": "s-garden", "project": "garden", "person": "boris", "name": "Boris", "created_ms": .number(base - 40 * minute)],
        ]
        received = [
            ["id": "r-ana-recipes", "project": "recipes", "group": "g-peer-ana-recipes", "person": "ana", "by": "Ana"],
            ["id": "r-boris-trip", "project": "trip", "group": "g-peer-boris-trip", "person": "boris", "by": "Boris"],
            // Shared before any agent ran in it: listed all the same.
            ["id": "r-ana-qa-hello", "project": "qa-hello", "group": "g-peer-ana-qa-hello", "person": "ana", "by": "Ana"],
        ]
        instances = [
            [
                "name": "ana", "display_name": "Ana", "port": 8798, "web_url": "https://host.tailnet.ts.net:8798",
                "state": "ready", "worker_running": true, "endpoint_up": true, "current": true, "link": "linked",
                "projects": [["name": "recipes", "machine": ["name": "recipes", "state": "running"]], ["name": "notes"]],
                "address": [
                    "state": "waiting", "service": "svc:muxscope-ana", "web_url": "https://host.tailnet.ts.net:8798/",
                    "note": "muxscope-ana.tailnet.ts.net is waiting for approval. First define svc:muxscope-ana at https://login.tailscale.com/admin/services (Advertise, then Define a Service: name muxscope-ana, endpoint tcp:443). Then approve host as its host there, or, once for every name, add the policy snippet to the tailnet policy. Until then: https://host.tailnet.ts.net:8798/",
                    "policy": "\"autoApprovers\": {\"services\": {\"svc:muxscope-ana\": [\"tag:server\"]}},\n\"grants\": [{\"src\": [\"autogroup:member\"], \"dst\": [\"svc:muxscope-ana\"], \"ip\": [\"tcp:443\"]}]",
                ],
            ],
            [
                "name": "boris", "display_name": "Boris", "port": 8799, "web_url": "https://host.tailnet.ts.net:8799",
                "state": "ready", "worker_running": false, "endpoint_up": false, "current": false, "link": "unreachable",
                "projects": [],
            ],
        ]
        projects = [
            "georgi": [
                [
                    "name": "groceries", "state": "running", "repo": "/home/georgi/projects/groceries", "origin": "existing",
                    "image_current": true, "memory": "4g", "agents": 1,
                    "shares": [["id": "s-groceries", "name": "Ana"]],
                ],
                [
                    "name": "garden", "state": "stopped", "repo": "/home/georgi/projects/garden", "origin": "new",
                    "image_current": false, "memory": "4g", "agents": 0, "unfetched": ["watering-v2"],
                    "shares": [["id": "s-garden", "name": "Boris"]],
                ],
                // A create a restart cut off, or that failed: recorded, with no machine and no job.
                [
                    "name": "half-made", "state": "absent", "repo": "/home/georgi/projects/half-made", "origin": "new",
                    "image_current": false, "memory": "4g", "agents": 0,
                ],
            ],
            "ana": [
                [
                    "name": "recipes", "state": "running", "repo": "/home/ana/projects/recipes", "origin": "clone",
                    "image_current": true, "memory": "4g", "agents": 2,
                ]
            ],
            "boris": [],
        ]
        receivedGroups = [
            ["id": "g-peer-ana-recipes", "name": "recipes", "shared_by": "Ana", "machine": ["name": "recipes", "state": "running"]],
            ["id": "g-peer-boris-trip", "name": "trip", "shared_by": "Boris", "machine": ["name": "trip", "state": "running"]],
            ["id": "g-peer-ana-qa-hello", "name": "qa-hello", "shared_by": "Ana"],
        ]
        receivedTopics = [
            ("ts1", "Meal plan", "idle", "g-peer-ana-recipes"), ("ts2", "Shopping list", "running", "g-peer-ana-recipes"),
            ("ts3", "Trip notes", "idle", "g-peer-boris-trip"),
        ]
        sharedTopics = [
            "ts1": ("r-ana-recipes", "ana"), "ts2": ("r-ana-recipes", "ana"), "ts3": ("r-boris-trip", "boris"),
        ]
    }

    // MARK: Lookups

    func person(_ name: String) -> [String: JSON]? { people.first { $0["name"]?.string == name } }
    func stateOf(_ name: String) -> String { person(name)?["state"]?.string ?? "unreachable" }
    func instance(_ name: String) -> [String: JSON]? { instances.first { $0["name"]?.string == name } }

    func setLink(_ name: String, _ state: String) {
        for index in people.indices where people[index]["name"]?.string == name { people[index]["state"] = .string(state) }
        for index in instances.indices where instances[index]["name"]?.string == name {
            instances[index]["link"] = .string(state)
        }
    }

    func receivedShare(topic: String) -> [String: JSON]? {
        sharedTopics[topic].flatMap { entry in received.first { $0["id"]?.string == entry.share } }
    }

    // MARK: Snapshot

    var features: [String: JSON] { ["admin": .bool(admin)] }

    var groups: [JSON] {
        guard Self.on else { return [] }
        let live = Set(received.compactMap { $0["group"]?.string })
        return [Self.gardenGroup] + receivedGroups.filter { live.contains($0["id"].string ?? "") }
    }

    /// The machine Georgi's chats of groceries run in, as the group carries it.
    func groupMachine(_ id: String) -> JSON? {
        Self.on && id == "g-groceries" ? ["name": "groceries", "state": "running"] : nil
    }

    func topics(_ make: (String, String, String, String) -> JSON) -> [JSON] {
        guard Self.on else { return [] }
        var all = removedProjects.contains("garden") ? [] : [make("t-garden", "Watering schedule", "exited", "g-garden")]
        for topic in receivedTopics where sharedTopics[topic.id] != nil { all.append(make(topic.id, topic.title, topic.state, topic.group)) }
        return all
    }

    /// What a chat's topic carries for sharing: `shared` and its machine for a
    /// received one, `shares` for a given one.
    func fields(_ id: String, group: String) -> [String: JSON] {
        guard Self.on else { return [:] }
        if let share = receivedShare(topic: id), let person = share["person"]?.string {
            let machine = receivedGroups.first { $0["id"].string == group }?["machine"] ?? nil
            return ["shared": ["by": share["by"] ?? "", "state": .string(stateOf(person))], "machine": machine]
        }
        var fields: [String: JSON] = [:]
        if id == "t-garden" { fields["machine"] = ["name": "garden", "state": "stopped"] }
        let project = id == "t-garden" ? "garden" : group == "g-groceries" ? "groceries" : nil
        guard let project else { return fields }
        let to = given.filter { $0["project"]?.string == project }.map { share -> JSON in ["id": share["id"] ?? "", "name": share["name"] ?? ""] }
        if !to.isEmpty { fields["shares"] = .array(to) }
        return fields
    }

    func messages(_ message: (Int, String?, String, Double, String, [String: JSON]) -> JSON) -> [JSON] {
        guard Self.on else { return [] }
        let chart: JSON = ["id": "b-chart", "mime": "image/png", "size": 100, "width": 3000, "height": 2000]
        let page: JSON = ["id": "page-mealplan", "mime": "text/html", "size": 1200, "file_name": "ana--recipes--2026-11-08-meal-plan.html"]
        var all: [JSON] = []
        func ana(_ via: JSON) -> JSON { ["kind": "person", "name": "Ana", "via": via] }
        // Ana's own prompt in her project: a card with her name, never this person's bubble.
        all.append(message(301, "ts1", "owner", -110, "Plan dinners for the week, vegetarian on Monday.", ["origin": ana(["kind": "app"]), "history": true]))
        all.append(message(
            302, "ts1", "agent", -108, "Here's the week. Monday is a lentil curry; the rest are on the page.",
            ["format": "markdown", "blobs": [page], "history": true]))
        all.append(message(303, "ts1", "agent", -107.9, "", ["kind": "image", "blobs": [chart], "history": true]))
        // This person's own prompt in the shared chat: a bubble, as anywhere.
        all.append(message(304, "ts1", "owner", -60, "Swap Thursday for something with tofu.", ["history": true, "outcome": "accepted"]))
        all.append(message(305, "ts1", "agent", -59, "Thursday is now a tofu stir-fry.", ["history": true]))
        // Ana's agent prompted this one: what of hers sent it shows on the card.
        all.append(message(
            306, "ts2", "owner", -25, "Turn the meal plan into a shopping list.",
            ["origin": ana(["kind": "agent", "name": "Planner"]), "history": true]))
        all.append(message(
            307, "ts3", "owner", -290, "Collect the train times for Saturday.",
            ["origin": ["kind": "person", "name": "Boris", "via": ["kind": "terminal"]], "history": true]))
        all.append(message(308, "ts3", "agent", -288, "The 08:12 and the 09:40 both reach Leipzig before noon.", ["history": true]))
        // Ana prompted groceries, which this person shares with her.
        all.append(message(309, "t-grocery", "owner", 6, "Add oat milk to the pantry list.", ["origin": ana(["kind": "app"]), "history": true]))
        all.append(message(310, "t-grocery", "agent", 6.5, "Added oat milk.", ["history": true]))
        all.append(message(311, "t-garden", "agent", -900, "Watering moves to 06:00 from Monday.", ["history": true]))
        // A note between Ana and this person, which the agent never saw.
        all.append(message(
            312, "ts1", "owner", -58, "@Georgi tofu works, I'll bring the soy sauce.",
            ["note": ["by": ["name": "ana", "display_name": "Ana"], "mentions": [["name": "georgi", "display_name": "Georgi", "me": true]]],
             "history": true]))
        return all
    }

    // MARK: Refusals

    /// Why the worker refuses this in a received chat: its sharer is out of
    /// reach, or `sharerOnly`, an action that stays the sharer's.
    func refusal(_ topic: String?, sharerOnly: Bool = false) -> (reason: String, message: String)? {
        guard Self.on, let topic, let share = receivedShare(topic: topic), let person = share["person"]?.string else { return nil }
        let by = share["by"]?.string ?? ""
        if stateOf(person) != "linked" { return ("peer_unreachable", "\(by)'s Muxscope is not reachable; nothing was sent.") }
        if sharerOnly { return ("sharer_only", "Only \(by), who shares this project, can do that.") }
        return nil
    }

    func agentsRefusal(_ frame: JSON) -> (reason: String, message: String)? {
        let args = frame["args"]
        let topic = args["topic"].string ?? args["id"].string
        if frame["action"] == "create", Self.on, let group = args["group"].string,
            let share = received.first(where: { $0["group"]?.string == group }), stateOf(share["person"]?.string ?? "") != "linked"
        {
            return ("peer_unreachable", "\(share["by"]?.string ?? "")'s Muxscope is not reachable; nothing was started.")
        }
        let shared: Set<String> = ["info", "commands", "interrupt", "resume", "mute"]
        let sharerOnly: Set<String> = ["stop", "delete", "rename", "keep", "avatar", "assign", "release", "managers"]
        let action = frame["action"].string ?? ""
        if shared.contains(action) { return refusal(topic) }
        if sharerOnly.contains(action) { return refusal(topic, sharerOnly: true) }
        return nil
    }

    /// A chat started in a received shared project joins it.
    func adopt(_ topic: String, title: String, group: String) {
        guard let share = received.first(where: { $0["group"]?.string == group }) else { return }
        sharedTopics[topic] = (share["id"]?.string ?? "", share["person"]?.string ?? "")
        receivedTopics.append((topic, title, "idle", group))
    }

    // MARK: Events

    var sharesValue: [String: JSON] {
        [
            "given": .array(given.map(JSON.object)),
            "received": .array(received.map { share in
                var share = share
                share["state"] = .string(stateOf(share["person"]?.string ?? ""))
                return .object(share)
            }),
        ]
    }

    func announceShares(_ socket: MockSocket) {
        var frame = sharesValue
        frame["type"] = "shares"
        socket.event(.object(frame))
    }

    func announcePeople(_ socket: MockSocket) { socket.event(["type": "people", "people": .array(people.map(JSON.object))]) }
    func announceJobs(_ socket: MockSocket) { socket.event(["type": "jobs", "jobs": .array(jobs.map(Self.labelled))]) }

    /// A job as the server sends it: its steps in words beside their names.
    static func labelled(_ job: [String: JSON]) -> JSON {
        var job = job
        let kind = job["kind"]?.string ?? ""
        let steps = job["steps"]?.array?.compactMap(\.string) ?? []
        job["labels"] = .array(steps.map { .string(stepTitle($0, kind: kind)) })
        job["step_label"] = .string(job["step"]?.string.map { stepTitle($0, kind: kind) } ?? "Starting")
        return .object(job)
    }

    /// A step in words, as the server's `Job::step_title` (crates/app-wire/src/lib.rs) says it.
    static func stepTitle(_ step: String, kind: String) -> String {
        let removing = kind == "instance_remove" || kind == "project_remove"
        let person = kind == "instance_add" || kind == "instance_update" || kind == "instance_remove"
        switch step {
        case "config": return "Write the configuration"
        case "image": return "Build the image"
        case "clone": return "Clone the repository"
        case "claude": return "Connect Claude"
        case "create": return "Create the machine"
        case "recreate": return "Recreate the machine"
        case "restart": return person ? "Restart their Muxscope" : "Start it after a reboot"
        case "ready": return kind == "instance_add" ? "Mark them ready" : "Ready"
        case "record": return "Record them"
        case "removing": return "Mark them as leaving"
        case "units": return "Set up the services that run their Muxscope"
        case "folder": return removing ? "Remove or keep their folder" : "Write their folder and settings"
        case "worker": return removing ? "Stop their Muxscope" : "Start their Muxscope"
        case "serve": return removing ? "Take back their address" : "Give them their address"
        case "master": return "Make their Master"
        case "machines": return removing ? "Remove their containers and volumes" : "Move their stopped machines to the new image"
        case "targets": return "Remove their Claude and git access"
        case "shares": return "End the shares"
        case "container": return "Remove the container"
        case "volumes": return "Delete the volumes"
        case "forget": return kind == "project_remove" ? "Forget the project" : "Forget them"
        default:
            let words = step.replacingOccurrences(of: "_", with: " ")
            return words.prefix(1).uppercased() + words.dropFirst()
        }
    }

    /// The chats of a person's shares, again, as their topic events.
    func refreshTopics(_ socket: MockSocket, person: String) {
        for (id, entry) in sharedTopics where entry.person == person {
            if let topic = socket.topicJSON(id) { socket.event(["type": "topic", "topic": topic]) }
        }
    }

    func refreshGiven(_ socket: MockSocket) {
        for id in ["t-grocery", "t-pantry", "t-garden"] {
            if let topic = socket.topicJSON(id) { socket.event(["type": "topic", "topic": topic]) }
        }
    }

    /// A received share ends: its chats go, as topic_deleted.
    func endReceived(_ socket: MockSocket, _ id: String) {
        received.removeAll { $0["id"]?.string == id }
        for (topic, entry) in sharedTopics where entry.share == id {
            sharedTopics[topic] = nil
            socket.event(["type": "topic_deleted", "topic": .string(topic)])
        }
        announceShares(socket)
    }

    func syncProjectShares() {
        for index in projects["georgi", default: []].indices {
            let name = projects["georgi"]![index]["name"]?.string
            let to = given.filter { $0["project"]?.string == name }.map { share -> JSON in ["id": share["id"] ?? "", "name": share["name"] ?? ""] }
            projects["georgi"]![index]["shares"] = to.isEmpty ? nil : .array(to)
        }
    }

    /// Starts a job whose steps each take `stepSeconds`; `-UITestJobFail` fails the first at a step.
    /// As the worker's: no `instance` on the admin's own machine, a null `step` before the first,
    /// and a `title` when its starter gave one.
    func startJob(
        _ socket: MockSocket, kind: String, instance: String?, target: String, steps: [String], title: String? = nil,
        done: @escaping () -> Void = {}
    ) -> String {
        let id = "job-\(nextJob)"
        nextJob += 1
        let failAt = failStep
        failStep = nil
        jobs.insert(
            [
                "id": .string(id), "kind": .string(kind), "instance": instance.flatMap { $0 == "georgi" ? nil : .string($0) } ?? .null,
                "target": .string(target), "step": .null, "steps": .array(steps.map(JSON.string)), "state": "running",
                "started_ms": .number((Date().timeIntervalSince1970 * 1000).rounded()),
            ], at: 0)
        if let title { jobs[0]["title"] = .string(title) }
        announceJobs(socket)
        Task { @MainActor in
            for (index, step) in steps.enumerated() {
                try? await Task.sleep(nanoseconds: UInt64(Self.stepSeconds * 1_000_000_000))
                guard let at = self.jobs.firstIndex(where: { $0["id"]?.string == id }) else { return }
                self.jobs[at]["step"] = .string(step)
                let now = JSON.number((Date().timeIntervalSince1970 * 1000).rounded())
                if failAt == step {
                    self.jobs[at]["state"] = "failed"
                    self.jobs[at]["error"] = .string(
                        "\(step): exit status 1\n" + (step == "image" ? "podman build: no space left on device" : "the command failed"))
                    self.jobs[at]["ended_ms"] = now
                    self.announceJobs(socket)
                    return
                }
                if index == steps.count - 1 {
                    self.jobs[at]["state"] = "done"
                    self.jobs[at]["ended_ms"] = now
                    done()
                }
                self.announceJobs(socket)
            }
        }
        return id
    }

    /// After launch: Ana ends a share, or prompts a chat shared with her, as the arguments say.
    func scheduleLaunchEvents(_ socket: MockSocket) {
        // Once per launch, on whichever connection is live when they fire.
        guard Self.on, !scheduled else { return }
        scheduled = true
        if let after = MockSharing.option("-UITestRevokeAfter", "MUX_REVOKE_AFTER").flatMap(Double.init) {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64(after * 1_000_000_000))
                // Only topic_deleted: the app says itself that the share ended.
                self.endReceived(MockSocket.live ?? socket, "r-ana-recipes")
            }
        }
        // `-UITestNewProject NAME` (MUX_NEW_PROJECT): a container project made elsewhere 3 s after launch, as from another device.
        if let name = MockSharing.option("-UITestNewProject", "MUX_NEW_PROJECT") {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                self.projects["georgi", default: []].append([
                    "name": .string(name), "state": "absent", "repo": .string("/home/georgi/projects/\(name)"),
                    "origin": "new", "image_current": true, "memory": "4g", "agents": 0,
                ])
                _ = self.startJob(MockSocket.live ?? socket, kind: "project_create", instance: nil, target: name, steps: Self.projectSteps) {
                    for at in self.projects["georgi", default: []].indices where self.projects["georgi"]![at]["name"]?.string == name {
                        self.projects["georgi"]![at]["state"] = "running"
                    }
                }
            }
        }
        if let after = MockSharing.option("-UITestPromptAfter", "MUX_PROMPT_AFTER").flatMap(Double.init) {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64(after * 1_000_000_000))
                (MockSocket.live ?? socket).emitMessage(topic: "t-grocery", from: "owner", text: "Add eggs too.", extra: ["origin": ["kind": "person", "name": "Ana", "via": ["kind": "app"]]])
            }
        }
        if let after = MockSharing.option("-UITestNoteAfter", "MUX_NOTE_AFTER").flatMap(Double.init) {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64(after * 1_000_000_000))
                (MockSocket.live ?? socket).emitMessage(
                    topic: "t-grocery", from: "owner", text: "@Georgi the oat milk is in, thanks!",
                    extra: ["note": ["by": ["name": "ana", "display_name": "Ana"], "mentions": [["name": "georgi", "display_name": "Georgi", "me": true]]]])
            }
        }
    }

    // MARK: Requests

    /// Answers `people`, `projects`, `shares`, `jobs`, `claude_login`, and `notes`; false for any other frame.
    func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard let type = frame["type"].string, ["people", "projects", "shares", "jobs", "claude_login", "notes"].contains(type) else {
            return false
        }
        let args = frame["args"]
        let action = frame["action"].string
        func reply(_ body: [String: JSON]) {
            var out: [String: JSON] = ["type": .string("\(type)_result"), "request": frame["request"]]
            if let action { out["action"] = .string(action) }
            for (key, value) in body { out[key] = value }
            // Off, at once, as a worker without sharing; on, after a moment, so spinners show.
            guard Self.on else { return socket.push(.object(out)) }
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 300_000_000)
                socket.push(.object(out))
            }
        }
        func ok(_ value: JSON = [:]) { reply(["ok": true, "value": value]) }
        func fail(_ reason: String, _ message: String) {
            reply(["ok": false, "uncertain": false, "reason": .string(reason), "message": .string(message)])
        }
        guard Self.on else {
            // A worker without sharing: nobody else on this computer.
            if type == "people" && action == "list" {
                ok(["people": [["name": "georgi", "display_name": "Georgi", "admin": false, "me": true, "state": "linked"]]])
            } else if type == "shares" && action == "list" {
                ok(["given": [], "received": []])
            } else if type == "jobs" && action == "list" {
                ok(["jobs": []])
            } else if type == "claude_login" {
                ok(["source": nil, "targets": [], "plugin": "unavailable"])
            } else if type == "notes" {
                fail("not_shared", "Only a shared chat has notes between people.")
            } else {
                fail("admin_only", "Only the admin's devices can do this.")
            }
            return true
        }
        switch type {
        case "people": people(frame, args, action, ok, fail, socket)
        case "projects": projects(frame, args, action, ok, fail, socket)
        case "shares": shares(args, action, ok, fail, socket)
        case "notes": notes(args, action, ok, fail, socket)
        case "jobs":
            if action == "list" { ok(["jobs": .array(jobs.map(Self.labelled))]) } else { fail("invalid", "Unsupported jobs action") }
        default:
            if admin { ok(claudeLogin()) } else { fail("admin_only", "Only the admin's devices can do this.") }
        }
        return true
    }

    /// The people of a shared chat besides this person: its sharer's, or those
    /// this person shares its project with.
    func chatPeople(_ topic: String) -> [JSON]? {
        if let share = receivedShare(topic: topic), let person = share["person"]?.string {
            let sharer: JSON = ["name": .string(person), "display_name": share["by"] ?? ""]
            // Ana shares recipes with Mira too.
            return person == "ana" ? [sharer, ["name": "mira", "display_name": "Mira"]] : [sharer]
        }
        let to = topic == "t-grocery" ? given.filter { $0["project"]?.string == "groceries" }
            : topic == "t-garden" ? given.filter { $0["project"]?.string == "garden" } : []
        let people = to.map { share -> JSON in ["name": share["person"] ?? "", "display_name": share["name"] ?? ""] }
        return people.isEmpty ? nil : people
    }

    /// Notes sent, as the app sent them, for tests.
    nonisolated(unsafe) static var notesSent: [JSON] = []

    private func notes(_ args: JSON, _ action: String?, _ ok: (JSON) -> Void, _ fail: (String, String) -> Void, _ socket: MockSocket) {
        let topic = args["topic"].string ?? ""
        guard let people = chatPeople(topic) else { return fail("not_shared", "Only a shared chat has notes between people.") }
        switch action {
        case "people":
            ok(["topic": .string(topic), "people": .array(people)])
        case "add":
            let names = args["mentions"].array?.compactMap(\.string) ?? []
            let mentioned = names.compactMap { name in people.first { $0["name"].string == name } }
            guard !names.isEmpty, mentioned.count == names.count else {
                return fail("not_in_chat", "Someone you named no longer sees this chat; nothing was sent.")
            }
            Self.notesSent.append(args)
            ok(["topic": .string(topic)])
            let text = args["text"].string ?? ""
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 400_000_000)
                (MockSocket.live ?? socket).emitMessage(
                    topic: topic, from: "owner", text: text,
                    extra: ["note": ["by": ["name": "georgi", "display_name": "Georgi", "me": true], "mentions": .array(mentioned)]])
            }
        default:
            fail("invalid", "Unknown notes action")
        }
    }

    private func people(
        _ frame: JSON, _ args: JSON, _ action: String?, _ ok: (JSON) -> Void, _ fail: (String, String) -> Void, _ socket: MockSocket
    ) {
        if action == "list" { return ok(["people": .array(people.map(JSON.object))]) }
        guard admin else { return fail("admin_only", "Only the admin's devices can do this.") }
        let name = args["name"].string ?? ""
        switch action {
        case "instances":
            ok(["instances": .array(instances.map(JSON.object))])
        case "add":
            guard instanceNameProblem(name) == nil else {
                return fail("invalid", "Lowercase letters, digits, dashes, and underscores, starting with a letter.")
            }
            if instance(name) != nil || name == "georgi" { return fail("exists", "\(name) already exists.") }
            let display = args["display_name"].string.flatMap { $0.isEmpty ? nil : $0 } ?? name.prefix(1).uppercased() + name.dropFirst()
            let job = startJob(socket, kind: "instance_add", instance: nil, target: name, steps: Self.instanceSteps) {
                let port = 8800 + self.instances.count
                self.instances.append([
                    "name": .string(name), "display_name": .string(display),
                    "port": .number(Double(port)), "web_url": .string("https://host.tailnet.ts.net:\(port)"), "state": "ready",
                    "worker_running": true, "endpoint_up": true, "current": true, "link": "linked", "projects": [],
                ])
                MockGiven.shared.added(name)
                self.people.append(["name": .string(name), "display_name": .string(display), "admin": false, "me": false, "state": "linked"])
                self.projects[name] = []
                // As the worker: Done carries the first code once their Muxscope linked;
                // "slowstart" stands for one that did not link in time.
                if name != "slowstart",
                    let at = self.jobs.firstIndex(where: { $0["kind"]?.string == "instance_add" && $0["target"]?.string == name })
                {
                    let code = String(("PAIR" + name.uppercased() + String(repeating: "X", count: 16)).prefix(20))
                    let url = "https://host.tailnet.ts.net:\(port)"
                    self.jobs[at]["pairing"] = [
                        "code": .string(code), "qr": .string("\(url)/#pair=\(code)"), "web_url": .string(url),
                        "expires_ms": .number((Date().timeIntervalSince1970 * 1000 + 600_000).rounded()),
                    ]
                }
                self.announcePeople(socket)
            }
            ok(["job": .string(job)])
        case "pair":
            guard let found = instance(name) else { return fail("unknown", "No such person.") }
            let display = found["display_name"]?.string ?? name
            if found["link"]?.string != "linked" { return fail("peer_unreachable", "\(display)'s Muxscope is not reachable.") }
            let code = String(("PAIR" + name.uppercased() + String(repeating: "X", count: 16)).prefix(20))
            let url = found["web_url"]?.string ?? ""
            ok([
                "code": .string(code), "qr": .string("\(url)/#pair=\(code)"), "web_url": .string(url),
                "expires_ms": .number((Date().timeIntervalSince1970 * 1000).rounded() + 10 * minute),
            ])
        case "update":
            let target = name.isEmpty ? "all" : name
            if !name.isEmpty && instance(name) == nil { return fail("unknown", "No such person.") }
            let job = startJob(socket, kind: "instance_update", instance: nil, target: target, steps: Self.updateSteps) {
                for index in self.instances.indices where name.isEmpty || self.instances[index]["name"]?.string == name {
                    self.instances[index]["current"] = true
                }
            }
            ok(["job": .string(job)])
        case "remove_plan":
            guard let found = instance(name) else { return fail("unknown", "No such person.") }
            let display = found["display_name"]?.string ?? name
            ok([
                "plan": .string("plan-\(name)"),
                "lines": [
                    .string("\(display)'s folder goes: their conversations, chats, paired devices, and their container projects with their clones."),
                    .string("Their Muxscope and the services that run it"),
                    .string("Their containers and volumes"),
                    .string("Shares to and from \(display)"),
                    .string("Their Claude and git access"),
                ],
            ])
        case "remove":
            let target = (args["plan"].string ?? "").replacingOccurrences(of: "plan-", with: "")
            guard instance(target) != nil else { return fail("changed", "What removing them takes changed; review it again.") }
            let job = startJob(socket, kind: "instance_remove", instance: nil, target: target, steps: Self.removeSteps) {
                self.instances.removeAll { $0["name"]?.string == target }
                self.people.removeAll { $0["name"]?.string == target }
                self.given.removeAll { $0["person"]?.string == target }
                for share in self.received where share["person"]?.string == target {
                    self.endReceived(socket, share["id"]?.string ?? "")
                }
                self.announcePeople(socket)
                self.announceShares(socket)
                self.refreshGiven(socket)
            }
            ok(["job": .string(job)])
        case "rename":
            let display = args["display_name"].string ?? ""
            guard instance(name) != nil else { return fail("unknown", "No such person.") }
            if displayNameProblem(display) != nil { return fail("invalid", "A display name is 1 to 40 characters, with no quotes.") }
            for index in instances.indices where instances[index]["name"]?.string == name { instances[index]["display_name"] = .string(display) }
            for index in people.indices where people[index]["name"]?.string == name { people[index]["display_name"] = .string(display) }
            for index in given.indices where given[index]["person"]?.string == name { given[index]["name"] = .string(display) }
            for index in received.indices where received[index]["person"]?.string == name { received[index]["by"] = .string(display) }
            announcePeople(socket)
            announceShares(socket)
            refreshTopics(socket, person: name)
            refreshGiven(socket)
            ok([:])
        default:
            fail("invalid", "Unknown people action.")
        }
    }

    private func projects(
        _ frame: JSON, _ args: JSON, _ action: String?, _ ok: (JSON) -> Void, _ fail: (String, String) -> Void, _ socket: MockSocket
    ) {
        let owner = args["instance"].string ?? "georgi"
        if args["instance"].string != nil {
            guard admin else { return fail("admin_only", "Only the admin's devices can do this.") }
            guard let found = instance(owner) else { return fail("unknown", "No such person.") }
            if found["link"]?.string != "linked" {
                return fail("peer_unreachable", "\(found["display_name"]?.string ?? owner)'s Muxscope is not reachable.")
            }
        }
        let list = projects[owner, default: []]
        let name = args["name"].string
        let index = list.firstIndex { $0["name"]?.string == name }
        func machine(_ change: (inout [String: JSON]) -> Void) {
            guard let index else { return fail("unknown", "No such container project.") }
            change(&projects[owner]![index])
            ok(["machine": .object(projects[owner]![index])])
        }
        switch action {
        case "list":
            ok(["projects": .array(list.map(JSON.object))])
        case "create":
            let from = args["from"]
            var project: String
            let origin: String
            if let folder = from["existing"].string {
                project = String(folder.split(separator: "/").last ?? "")
                origin = "existing"
                // A folder named plain-* is no git repository: the app offers to make it one.
                if project.hasPrefix("plain-") && args["make_git"] != true { return fail("not_git", "\(folder) is not a git repository.") }
                // A folder named missing-* is not there: refused with the worker's sentence.
                if project.hasPrefix("missing-") { return fail("invalid", "\(folder) does not exist: No such file or directory") }
            } else if let new = from["new"].string {
                project = new
                origin = "new"
            } else if let url = from["clone"].string {
                project = from["name"].string ?? ProjectSource.cloneName(url)
                origin = "clone"
            } else {
                return fail("invalid", "Say what to make it from: existing, new, or clone.")
            }
            // As the worker does: the typed name folds; only nothing left is refused.
            guard let folded = ProjectSource.machineName(project) else {
                return fail("invalid", "“\(project.trimmingCharacters(in: .whitespaces))” has no letters or digits a project name can use")
            }
            let typed = project.trimmingCharacters(in: .whitespaces)
            project = folded
            // A Retry reruns a create that never finished: each step checks before it acts.
            let unfinished = list.contains { $0["name"]?.string == project && $0["state"]?.string == "absent" }
            if !unfinished && list.contains(where: { $0["name"]?.string == project }) {
                return fail(
                    "exists",
                    typed == project
                        ? "\(project) is already a container project"
                        : "“\(typed)” becomes \(project), which is already a container project")
            }
            if !unfinished { projects[owner, default: []].append([
                "name": .string(project), "state": "absent", "repo": .string("/home/\(owner)/projects/\(project)"),
                "origin": .string(origin), "image_current": true, "memory": "4g", "agents": 0,
            ]) }
            let steps = Self.projectSteps.filter { $0 != "clone" || origin == "clone" }
            let job = startJob(socket, kind: "project_create", instance: owner, target: project, steps: steps) {
                for at in self.projects[owner, default: []].indices where self.projects[owner]![at]["name"]?.string == project {
                    self.projects[owner]![at]["state"] = "running"
                }
                for at in self.instances.indices where self.instances[at]["name"]?.string == owner {
                    var list = self.instances[at]["projects"]?.array ?? []
                    list.append(["name": .string(project), "machine": ["name": .string(project), "state": "running"]])
                    self.instances[at]["projects"] = .array(list)
                }
            }
            ok(["job": .string(job)])
        // As the worker's: a start reads stopped until the machine links, a stop reads
        // its link ended first; each settles a few seconds later.
        case "finish":
            guard let index, let name else { return fail("unknown", "No such container project.") }
            guard list[index]["state"]?.string == "absent" else { return fail("exists", "\(name) is already a container project") }
            let job = startJob(socket, kind: "project_create", instance: owner, target: name, steps: Self.projectSteps) {
                for at in self.projects[owner, default: []].indices where self.projects[owner]![at]["name"]?.string == name {
                    self.projects[owner]![at]["state"] = "running"
                    self.projects[owner]![at]["image_current"] = true
                }
            }
            ok(["job": .string(job)])
        case "start", "stop":
            guard let index else { return fail("unknown", "No such container project.") }
            let target = action == "start" ? "running" : "stopped"
            if action == "stop" {
                projects[owner]![index]["state"] = "unreachable"
                projects[owner]![index]["error"] = "The machine's event channel closed"
            }
            ok(["name": .string(name ?? ""), "said": .string(action == "start" ? "Started \(name ?? "")" : "Stopped \(name ?? "")")])
            let settled = name
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                for at in self.projects[owner, default: []].indices where self.projects[owner]![at]["name"]?.string == settled {
                    self.projects[owner]![at]["state"] = .string(target)
                    self.projects[owner]![at]["error"] = nil
                }
            }
        case "fetch":
            guard let index else { return fail("unknown", "No such container project.") }
            let count = projects[owner]![index]["unfetched"]?.array?.count ?? 0
            projects[owner]![index]["unfetched"] = []
            ok(["name": .string(name ?? ""), "said": .string("Fetched \(count) branches into the machine/ remote")])
        case "update": machine { $0["image_current"] = true }
        case "recreate":
            guard let index, let name else { return fail("unknown", "No such container project.") }
            // As the worker: a running machine is recreated only when the person said to stop it.
            if list[index]["state"]?.string == "running" && args["stop"] != true {
                return fail("machine_busy", "\(name) is running. Recreating it stops it first, which ends its agents.")
            }
            let job = startJob(socket, kind: "machine_recreate", instance: owner, target: name, steps: ["recreate"]) {
                for at in self.projects[owner, default: []].indices where self.projects[owner]![at]["name"]?.string == name {
                    self.projects[owner]![at]["state"] = "running"
                    self.projects[owner]![at]["image_current"] = true
                }
            }
            ok(["job": .string(job)])
        case "remove_plan":
            guard let index else { return fail("unknown", "No such container project.") }
            let project = list[index]
            let repo = project["repo"]?.string ?? ""
            // As the worker's: its volumes and clone always go; the folder Muxscope made goes too,
            // one the person brought only when asked; what would be lost is said first.
            let folderOptional = project["origin"]?.string == "existing"
            let deleteFolder = !folderOptional || args["delete_folder"] == true
            var lines = ["The container \(name ?? "")"]
            // As the worker's: each of its conversations, deleted with its chats.
            if owner == "georgi" && name == "garden" && !removedProjects.contains("garden") {
                lines.append("Its conversation Watering schedule, with its chats and topics")
            }
            lines.append("Its volumes and its clone")
            let ending = given.filter { $0["project"]?.string == name }.compactMap { $0["name"]?.string }
            if !ending.isEmpty { lines.append("Shares that end: \(ending.joined(separator: ", "))") }
            lines.append(
                deleteFolder
                    ? (folderOptional ? "Your folder \(repo), as you asked" : "Its folder \(repo), which Muxscope made")
                    : "Your folder \(repo) stays")
            var warnings: [String] = []
            if deleteFolder && name == "garden" {
                warnings.append("2 changes and 1 commit in \(repo) aren't pushed anywhere and will be lost")
            }
            let unfetched = (project["unfetched"]?.array ?? []).compactMap(\.string)
            if !unfetched.isEmpty {
                warnings.append(
                    "In the machine, \(unfetched.count) \(unfetched.count == 1 ? "branch" : "branches") not fetched (\(unfetched.joined(separator: ", "))) \(unfetched.count == 1 ? "isn't" : "aren't") pushed anywhere and will be lost")
            }
            lines += warnings
            ok([
                "plan": .string("\(owner)|\(name ?? "")|\(deleteFolder)"), "lines": .array(lines.map(JSON.string)),
                "warnings": .array(warnings.map(JSON.string)), "folder": .string(repo),
                "folder_optional": .bool(folderOptional), "delete_folder": .bool(deleteFolder),
            ])
        case "remove":
            let parts = (args["plan"].string ?? "").split(separator: "|").map(String.init)
            guard parts.count == 3, parts[0] == owner, let at = list.firstIndex(where: { $0["name"]?.string == parts[1] }) else {
                return fail("changed", "This project changed; review the removal again.")
            }

            let target = parts[1]
            let steps = Self.projectRemoveSteps
            let job = startJob(socket, kind: "project_remove", instance: owner, target: target, steps: steps) {
                self.projects[owner]?.removeAll { $0["name"]?.string == target }
                self.given.removeAll { $0["project"]?.string == target }
                // Its conversations go as a confirmed deletion, with their chats.
                if owner == "georgi" && target == "garden" {
                    self.removedProjects.insert(target)
                    socket.event(["type": "topic_deleted", "topic": "t-garden"])
                }
                self.announceShares(socket)
                self.refreshGiven(socket)
            }
            ok(["job": .string(job)])
        default:
            fail("invalid", "Unknown projects action.")
        }
    }

    private func shares(_ args: JSON, _ action: String?, _ ok: (JSON) -> Void, _ fail: (String, String) -> Void, _ socket: MockSocket) {
        func changed() {
            syncProjectShares()
            announceShares(socket)
            refreshGiven(socket)
        }
        switch action {
        case "list":
            ok(.object(sharesValue))
        case "share":
            guard let person = person(args["person"].string ?? "") else { return fail("unknown", "No such person.") }
            if person["me"] == true { return fail("invalid", "You cannot share with yourself.") }
            guard let project = args["project"].string, projects["georgi", default: []].contains(where: { $0["name"]?.string == project })
            else { return fail("not_container", "Only container projects can be shared.") }
            let name = person["name"]?.string
            if let same = given.first(where: { $0["person"]?.string == name && $0["project"]?.string == project }) {
                return ok(["share": .object(same)])
            }
            let entry: [String: JSON] = [
                "id": .string("s-\(nextShare)"), "project": .string(project), "person": person["name"] ?? "",
                "name": person["display_name"] ?? "", "created_ms": .number((Date().timeIntervalSince1970 * 1000).rounded()),
            ]
            nextShare += 1
            given.append(entry)
            changed()
            ok(["share": .object(entry)])
        case "unshare":
            guard given.contains(where: { $0["id"] == args["id"] }) else { return fail("share_none", "No such share.") }
            given.removeAll { $0["id"] == args["id"] }
            changed()
            ok([:])
        case "leave":
            guard let share = received.first(where: { $0["id"] == args["id"] }) else { return fail("share_none", "This is not shared with you.") }
            if stateOf(share["person"]?.string ?? "") != "linked" {
                return fail("peer_unreachable", "\(share["by"]?.string ?? "")'s Muxscope is not reachable.")
            }
            endReceived(socket, share["id"]?.string ?? "")
            ok([:])
        default:
            fail("invalid", "Unknown shares action.")
        }
    }

    /// The proxy's report (CONTRACT-proxy.md section 6), never a token.
    func claudeLogin() -> JSON {
        let now = (Date().timeIntervalSince1970 * 1000).rounded()
        func target(
            _ id: String, _ kind: String, _ instance: String?, _ machine: String?, _ state: String, _ ago: Double?, _ requests: Int,
            _ input: Int, _ output: Int
        ) -> JSON {
            [
                "id": .string(id), "kind": .string(kind), "instance": instance.map(JSON.string) ?? .null,
                "machine": machine.map(JSON.string) ?? .null, "state": .string(state),
                "last_used_ms": ago.map { .number(now - $0) } ?? .null, "requests": .number(Double(requests)),
                "input_tokens": .number(Double(input)), "output_tokens": .number(Double(output)), "error": .null,
            ]
        }
        return [
            "source": ["present": true, "expires_ms": .number(now + 3 * 3_600_000), "refreshed_ms": .number(now - 5 * 3_600_000), "refresh": "ok"],
            "targets": [
                target("machine:groceries", "machine", nil, "groceries", "active", 20_000, 42, 120_000, 8000),
                target("machine:garden", "machine", nil, "garden", "ready", 8 * 3_600_000, 0, 0, 0),
                target("instance:ana", "instance", "ana", nil, "ready", 40 * minute, 7, 31000, 2100),
                target("instance:ana/machine:recipes", "machine", "ana", "recipes", "active", 5000, 18, 64000, 5200),
                target("instance:boris", "instance", "boris", nil, "waiting", nil, 0, 0, 0),
            ],
        ]
    }
}

#endif
