import Foundation
import VendettaKit

#if DEBUG

/// The mock's sharing world, as web/mock/sharing.ts has it: this device's person
/// is the admin, Georgi; Ana shares her sandbox project recipes and Boris
/// his trip, his Vendetta out of reach; Georgi shares groceries with Ana and
/// garden with Boris. Shares are whole projects, in full.
/// Off unless `-UITestSharing` (or MUX_SHARING) is given, so the other fixtures
/// stay as they are. More launch arguments (or MUX_NOT_ADMIN, MUX_PEER,
/// MUX_JOB_FAIL, MUX_REVOKE_AFTER, MUX_PROMPT_AFTER), for screens:
///   -UITestNotAdmin               the device's person is not the admin
///   -UITestPeer ana=unreachable   a person's link at launch
///   -UITestJobFail image          the next job fails at that step
///   -UITestRevokeAfter 4          Ana ends the recipes share after 4 seconds
///   -UITestPromptAfter 4          Ana prompts Grocery list after 4 seconds
///   -UITestShareRefuse            flipping a People switch is refused: their Vendetta is out of reach (MUX_SHARE_REFUSE)
///   -UITestNoteAfter 4            Ana writes Georgi a note in Grocery list after 4 seconds (MUX_NOTE_AFTER)
final class MockSharing: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockSharing()

    /// Tests turn the mock's sharing on without a launch argument.
    nonisolated(unsafe) static var testing = false

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestSharing") || ProcessInfo.processInfo.environment["MUX_SHARING"] != nil
    }

    // The worker's own steps (src/people/members, src/people/sandboxes/container.rs).
    static let addSteps = ["record", "units", "folder", "worker", "serve", "ready", "image", "master"]
    static let updateSteps = ["image", "units", "folder", "restart", "sandboxes"]
    static let removeSteps = ["removing", "serve", "sandboxes", "worker", "targets", "folder", "forget"]
    static let projectSteps = ["config", "image", "clone", "claude", "create", "restart", "ready"]
    static let projectRemoveSteps = ["shares", "sandbox", "forget"]
    static let stepSeconds = 0.6

    let base = (Date().timeIntervalSince1970 * 1000).rounded()
    let minute = 60_000.0
    var admin = !ProcessInfo.processInfo.arguments.contains("-UITestNotAdmin")
        && ProcessInfo.processInfo.environment["MUX_NOT_ADMIN"] == nil
    var people: [[String: JSON]] = []
    var given: [[String: JSON]] = []
    var received: [[String: JSON]] = []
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
    /// Sandbox projects removed: their conversations went with them.
    var removedProjects: Set<String> = []
    /// The garden project of Georgi's: its group and chat exist only in this world.
    var gardenGroup: JSON { ["id": "g-garden", "name": "garden", "sandbox": gardenSandbox] }
    /// Garden's sandbox as its chat and group carry it: stopped, or updating while it is made again.
    var gardenSandbox: JSON {
        let updating = projects["georgi"]?.first { $0["name"]?.string == "garden" }?["state"]?.string == "updating"
        return ["name": "garden", "state": .string(updating ? "updating" : "stopped")]
    }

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
        projects = [
            "georgi": [
                [
                    "name": "groceries", "state": "running", "repo": "/home/georgi/projects/groceries", "origin": "existing",
                    "image_current": true, "memory": "4g", "agents": 1,
                    "shares": [["id": "s-groceries", "name": "Ana"]],
                ],
                // On the SSH host lab.
                [
                    "name": "garden", "state": "stopped", "repo": "/home/georgi/projects/garden", "origin": "new",
                    "image_current": false, "memory": "4g", "agents": 0, "unfetched": ["watering-v2"],
                    "shares": [["id": "s-garden", "name": "Boris"]], "host": "lab",
                ],
                // A create a restart cut off, or that failed: recorded, with no sandbox and no job.
                [
                    "name": "half-made", "state": "absent", "repo": "/home/georgi/projects/half-made", "origin": "new",
                    // No limit set anywhere: the worker sends memory null.
                    "image_current": false, "memory": nil, "agents": 0, "runtime": "docker",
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
        // `-UITestUpdating NAME` (MUX_UPDATING): that project of Georgi's is being made again on a
        // new image, as the update of every sandbox does, the job on its middle step.
        if let updating = MockSharing.option("-UITestUpdating", "MUX_UPDATING") {
            for at in projects["georgi", default: []].indices where projects["georgi"]![at]["name"]?.string == updating {
                projects["georgi"]![at]["state"] = "updating"
                projects["georgi"]![at]["error"] = "podman container: timed out"
            }
            jobs = [[
                "id": "job-update", "kind": "sandboxes_update", "person": .null, "target": "all", "step": "sandboxes",
                "steps": ["image", "sandboxes", "cleanup"], "state": "running",
                "started_ms": .number(base - 2 * minute),
            ]]
        }
        receivedGroups = [
            ["id": "g-peer-ana-recipes", "name": "recipes", "shared_by": "Ana", "sandbox": ["name": "recipes", "state": "running"]],
            ["id": "g-peer-boris-trip", "name": "trip", "shared_by": "Boris", "sandbox": ["name": "trip", "state": "running"]],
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

    func setLink(_ name: String, _ state: String) {
        for index in people.indices where people[index]["name"]?.string == name { people[index]["state"] = .string(state) }
    }

    func receivedShare(topic: String) -> [String: JSON]? {
        sharedTopics[topic].flatMap { entry in received.first { $0["id"]?.string == entry.share } }
    }

    // MARK: Snapshot

    var features: [String: JSON] { ["admin": .bool(admin)] }

    var groups: [JSON] {
        guard Self.on else { return [] }
        let live = Set(received.compactMap { $0["group"]?.string })
        return [gardenGroup] + receivedGroups.filter { live.contains($0["id"].string ?? "") }
    }

    /// The sandbox Georgi's chats of groceries run in, as the group carries it.
    func groupSandbox(_ id: String) -> JSON? {
        Self.on && id == "g-groceries" ? ["name": "groceries", "state": "running"] : nil
    }

    func topics(_ make: (String, String, String, String) -> JSON) -> [JSON] {
        guard Self.on else { return [] }
        var all = removedProjects.contains("garden") ? [] : [make("t-garden", "Watering schedule", "exited", "g-garden")]
        for topic in receivedTopics where sharedTopics[topic.id] != nil { all.append(make(topic.id, topic.title, topic.state, topic.group)) }
        return all
    }

    /// What a chat's topic carries for sharing: `shared` and its sandbox for a
    /// received one, `shares` for a given one.
    func fields(_ id: String, group: String) -> [String: JSON] {
        guard Self.on else { return [:] }
        if let share = receivedShare(topic: id), let person = share["person"]?.string {
            let sandbox = receivedGroups.first { $0["id"].string == group }?["sandbox"] ?? nil
            return ["shared": ["by": share["by"] ?? "", "state": .string(stateOf(person))], "sandbox": sandbox]
        }
        var fields: [String: JSON] = [:]
        if id == "t-garden" { fields["sandbox"] = gardenSandbox }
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
        if stateOf(person) != "linked" { return ("peer_unreachable", "\(by)'s Vendetta is not reachable; nothing was sent.") }
        if sharerOnly { return ("sharer_only", "Only \(by), who shares this project, can do that.") }
        return nil
    }

    func agentsRefusal(_ frame: JSON) -> (reason: String, message: String)? {
        let args = frame["args"]
        let topic = args["topic"].string ?? args["id"].string
        if frame["action"] == "create", Self.on, let group = args["group"].string,
            let share = received.first(where: { $0["group"]?.string == group }), stateOf(share["person"]?.string ?? "") != "linked"
        {
            return ("peer_unreachable", "\(share["by"]?.string ?? "")'s Vendetta is not reachable; nothing was started.")
        }
        let shared: Set<String> = ["info", "commands", "interrupt", "resume", "mute"]
        let sharerOnly: Set<String> = ["stop", "force_stop", "restart", "delete", "rename", "keep", "avatar", "assign", "release", "managers"]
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
        let removing = kind == "people_remove" || kind == "project_remove"
        let person = kind == "people_add" || kind == "people_update" || kind == "people_remove"
        if kind.hasPrefix("host_") {
            switch step {
            case "image": return "Get the host image"
            case "disks": return "Make its disks"
            case "boot", "start": return "Start the VM"
            case "enroll": return "Join the fleet"
            case "linked": return "Wait for its worker to link"
            case "stop": return "Stop the VM"
            case "update": return "Make a new OS disk"
            case "leave": return "Leave the fleet"
            case "destroy": return "Delete the VM and its disks"
            case "forget": return "Forget it"
            default: break
            }
        }
        switch step {
        case "image" where kind == "sandboxes_update": return "Get the new image"
        case "sandboxes" where kind == "sandboxes_update": return "Update each sandbox when it is idle"
        case "cleanup": return "Remove old images"
        case "config": return "Write the configuration"
        case "image": return "Build the image"
        case "clone": return "Clone the repository"
        case "claude": return "Connect Claude"
        case "create": return "Create the sandbox"
        case "recreate": return "Recreate the sandbox"
        case "restart": return person ? "Restart their Vendetta" : "Start it after a reboot"
        case "ready": return kind == "people_add" ? "Mark them ready" : "Ready"
        case "record": return "Record them"
        case "removing": return "Mark them as leaving"
        case "units": return "Set up the services that run their Vendetta"
        case "folder": return removing ? "Remove or keep their folder" : "Write their folder and settings"
        case "worker": return removing ? "Stop their Vendetta" : "Start their Vendetta"
        case "serve": return removing ? "Take back their address" : "Give them their address"
        case "master": return "Make their Master"
        case "sandboxes": return removing ? "Remove their containers and volumes" : "Move their stopped sandboxes to the new image"
        case "targets": return "Remove their Claude and git access"
        case "shares": return "End the shares"
        case "sandbox": return "Remove the sandbox"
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
    /// As the worker's: no `person` on the admin's own host, a null `step` before the first,
    /// and a `title` when its starter gave one.
    func startJob(
        _ socket: MockSocket, kind: String, person: String?, target: String, steps: [String], title: String? = nil,
        done: @escaping () -> Void = {}
    ) -> String {
        let id = "job-\(nextJob)"
        nextJob += 1
        let failAt = failStep
        failStep = nil
        jobs.insert(
            [
                "id": .string(id), "kind": .string(kind), "person": person.flatMap { $0 == "georgi" ? nil : .string($0) } ?? .null,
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
        // `-UITestNewProject NAME` (MUX_NEW_PROJECT): a sandbox project made elsewhere 3 s after launch, as from another device.
        if let name = MockSharing.option("-UITestNewProject", "MUX_NEW_PROJECT") {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                self.projects["georgi", default: []].append([
                    "name": .string(name), "state": "absent", "repo": .string("/home/georgi/projects/\(name)"),
                    "origin": "new", "image_current": true, "memory": "4g", "agents": 0,
                ])
                _ = self.startJob(MockSocket.live ?? socket, kind: "project_create", person: nil, target: name, steps: Self.projectSteps) {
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

    /// Answers `people`, `projects`, `shares`, `jobs`, and `notes`; false for any other frame.
    func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard let type = frame["type"].string, ["people", "projects", "shares", "jobs", "notes", "sharing"].contains(type) else {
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
        // The admin's people and sharing, from the shared fixture.
        if admin, MockPeople.shared.handle(type, action, args, ok, fail, socket) { return true }
        guard Self.on else {
            // A worker without sharing: nobody else on this host.
            if type == "people" && action == "list" {
                ok(["people": [["name": "georgi", "display_name": "Georgi", "admin": false, "me": true, "state": "linked"]]])
            } else if type == "shares" && action == "list" {
                ok(["given": [], "received": []])
            } else if type == "jobs" && action == "list" {
                ok(["jobs": []])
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
        default:
            if action == "list" { ok(["jobs": .array(jobs.map(Self.labelled))]) } else { fail("invalid", "Unsupported jobs action") }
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
        _ = name
        switch action {
        default:
            fail("invalid", "Unknown people action.")
        }
    }

    private func projects(
        _ frame: JSON, _ args: JSON, _ action: String?, _ ok: (JSON) -> Void, _ fail: (String, String) -> Void, _ socket: MockSocket
    ) {
        let owner = args["person"].string ?? "georgi"
        if args["person"].string != nil {
            guard admin else { return fail("admin_only", "Only the admin's devices can do this.") }
            guard let found = person(owner) else { return fail("unknown", "No such person.") }
            if found["state"]?.string != "linked" {
                return fail("peer_unreachable", "\(found["display_name"]?.string ?? owner)'s Vendetta is not reachable.")
            }
        }
        let list = projects[owner, default: []]
        let name = args["name"].string
        let index = list.firstIndex { $0["name"]?.string == name }
        func sandbox(_ change: (inout [String: JSON]) -> Void) {
            guard let index else { return fail("unknown", "No such sandbox project.") }
            change(&projects[owner]![index])
            ok(["sandbox": .object(projects[owner]![index])])
        }
        switch action {
        case "list":
            // The hosts a new one can run on: the admin's own, none for a person.
            let hosts: JSON = admin && owner == "georgi" ? [["name": "lab", "tags": ["gpu"]], ["name": "studio"]] : []
            ok(["projects": .array(list.map(JSON.object)), "hosts": hosts])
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
            guard let folded = ProjectSource.sandboxName(project) else {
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
                        ? "\(project) is already a sandbox project"
                        : "“\(typed)” becomes \(project), which is already a sandbox project")
            }
            if let host = args["host"].string, !(admin && owner == "georgi" && ["lab", "studio"].contains(host)) {
                return fail("invalid", "No host \(host) in [hosts]")
            }
            if !unfinished {
                var made: [String: JSON] = [
                    "name": .string(project), "state": "absent", "repo": .string("/home/\(owner)/projects/\(project)"),
                    "origin": .string(origin), "image_current": true, "memory": "4g", "agents": 0,
                ]
                if let host = args["host"].string { made["host"] = .string(host) }
                projects[owner, default: []].append(made)
            }
            let steps = Self.projectSteps.filter { $0 != "clone" || origin == "clone" }
            let job = startJob(socket, kind: "project_create", person: owner, target: project, steps: steps) {
                for at in self.projects[owner, default: []].indices where self.projects[owner]![at]["name"]?.string == project {
                    self.projects[owner]![at]["state"] = "running"
                }
            }
            ok(["job": .string(job)])
        // As the worker's: a start reads stopped until the sandbox links, a stop reads
        // its link ended first; each settles a few seconds later.
        case "finish":
            guard let index, let name else { return fail("unknown", "No such sandbox project.") }
            guard list[index]["state"]?.string == "absent" else { return fail("exists", "\(name) is already a sandbox project") }
            let job = startJob(socket, kind: "project_create", person: owner, target: name, steps: Self.projectSteps) {
                for at in self.projects[owner, default: []].indices where self.projects[owner]![at]["name"]?.string == name {
                    self.projects[owner]![at]["state"] = "running"
                    self.projects[owner]![at]["image_current"] = true
                }
            }
            ok(["job": .string(job)])
        case "start", "stop":
            guard let index else { return fail("unknown", "No such sandbox project.") }
            let target = action == "start" ? "running" : "stopped"
            if action == "stop" {
                projects[owner]![index]["state"] = "unreachable"
                projects[owner]![index]["error"] = "The sandbox's event channel closed"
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
            guard let index else { return fail("unknown", "No such sandbox project.") }
            let count = projects[owner]![index]["unfetched"]?.array?.count ?? 0
            projects[owner]![index]["unfetched"] = []
            ok(["name": .string(name ?? ""), "said": .string("Fetched \(count) branches into the sandbox/ remote")])
        case "update": sandbox { $0["image_current"] = true }
        case "recreate":
            guard let index, let name else { return fail("unknown", "No such sandbox project.") }
            // As the worker: a running sandbox is recreated only when the person said to stop it.
            if list[index]["state"]?.string == "running" && args["stop"] != true {
                return fail("sandbox_busy", "\(name) is running. Recreating it stops it first, which ends its agents.")
            }
            // As the worker's: updating while it is made again.
            projects[owner]![index]["state"] = "updating"
            let job = startJob(socket, kind: "sandbox_recreate", person: owner, target: name, steps: ["recreate"]) {
                for at in self.projects[owner, default: []].indices where self.projects[owner]![at]["name"]?.string == name {
                    self.projects[owner]![at]["state"] = "running"
                    self.projects[owner]![at]["image_current"] = true
                }
            }
            ok(["job": .string(job)])
        case "remove_plan":
            guard let index else { return fail("unknown", "No such sandbox project.") }
            let project = list[index]
            let repo = project["repo"]?.string ?? ""
            // As the worker's: its volumes and clone always go; the folder Vendetta made goes too,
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
                    ? (folderOptional ? "Your folder \(repo), as you asked" : "Its folder \(repo), which Vendetta made")
                    : "Your folder \(repo) stays")
            var warnings: [String] = []
            if deleteFolder && name == "garden" {
                warnings.append("2 changes and 1 commit in \(repo) aren't pushed anywhere and will be lost")
            }
            let unfetched = (project["unfetched"]?.array ?? []).compactMap(\.string)
            if !unfetched.isEmpty {
                warnings.append(
                    "In the sandbox, \(unfetched.count) \(unfetched.count == 1 ? "branch" : "branches") not fetched (\(unfetched.joined(separator: ", "))) \(unfetched.count == 1 ? "isn't" : "aren't") pushed anywhere and will be lost")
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
            let job = startJob(socket, kind: "project_remove", person: owner, target: target, steps: steps) {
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
            else { return fail("not_sandbox", "Only sandbox projects can be shared.") }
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
                return fail("peer_unreachable", "\(share["by"]?.string ?? "")'s Vendetta is not reachable.")
            }
            endReceived(socket, share["id"]?.string ?? "")
            ok([:])
        default:
            fail("invalid", "Unknown shares action.")
        }
    }
}


// MARK: People and sharing, from fixtures/kit/people_overview.json

/// `people_overview`, the `people_*` methods, and `sharing_*` as the fixture has them
/// (docs/dev/plans/sharing.md, Mock fixture): `sharing_set` changes the entries, and
/// every list, `line`, and `on` is worked out again with the resolver's rules. Share,
/// unshare, and leave of the fixture's projects change it too. `-UITestJobFail STEP`
/// (MUX_JOB_FAIL) fails an add at that step.
final class MockPeople: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockPeople()

    static let kindOrder = ["claude", "codex", "agy", "git", "voice", "skill", "mcp", "vault", "item"]
    static let stepSeconds = 0.4

    var fixture: JSON = .null
    var entries: [(to: String, what: String)] = []
    var overview: [String: JSON] = [:]
    /// Each thing's kind, title, and detail, by `what`.
    var catalog: [String: (kind: String, title: String, detail: String)] = [:]
    /// Running projects a Claude change waits for, by target.
    var restarts: [String: [String]] = [:]
    var nextJob = 100
    var failStep = MockSharing.option("-UITestJobFail", "MUX_JOB_FAIL")

    init() { reset() }

    func reset() {
        fixture = (try? JSON.parse(MockPeopleFixture.json)) ?? .null
        entries = (fixture["entries"].array ?? []).compactMap { entry in
            guard let to = entry["to"].string, let what = entry["what"].string else { return nil }
            return (to, what)
        }
        overview = Self.object(fixture["overview"])
        restarts = [:]
        catalog = [:]
        func note(_ item: JSON, kind: String? = nil) {
            guard let what = item["what"].string, catalog[what] == nil else { return }
            let kind = item["kind"].string ?? kind ?? String(what.split(separator: ":").first ?? "")
            catalog[what] = (kind, item["title"].string ?? what, item["detail"].string ?? "")
        }
        func walk(_ json: JSON) {
            switch json {
            case .object(let object):
                if object["what"]?.string != nil && object["title"]?.string != nil { note(json) }
                object.values.forEach(walk)
            case .array(let array): array.forEach(walk)
            default: break
            }
        }
        walk(fixture)
        // The admin's Codex and Google logins, from the target's Claude source.
        catalog["codex"] = catalog["codex"] ?? ("codex", "Codex", "Your ChatGPT login, from the coordinator")
        catalog["agy"] = catalog["agy"] ?? ("agy", "Antigravity", "Your Google login, from the coordinator")
    }

    static func object(_ json: JSON) -> [String: JSON] {
        if case .object(let object) = json { return object }
        return [:]
    }

    var people: [[String: JSON]] { (overview["people"]?.array ?? []).map(Self.object) }

    func person(_ name: String) -> [String: JSON]? { people.first { $0["name"]?.string == name } }

    func updatePerson(_ name: String, _ change: (inout [String: JSON]) -> Void) {
        overview["people"] = .array(people.map { person in
            var person = person
            if person["name"]?.string == name { change(&person) }
            return .object(person)
        })
    }

    var myProjects: [[String: JSON]] { (Self.object(overview["me"] ?? .null)["projects"]?.array ?? []).map(Self.object) }

    func updateMine(_ change: (inout [[String: JSON]]) -> Void) {
        var me = Self.object(overview["me"] ?? .null)
        var projects = myProjects
        change(&projects)
        me["projects"] = .array(projects.map(JSON.object))
        overview["me"] = .object(me)
    }

    // MARK: The resolver

    /// The worker's `[claude] login` in the mock: the coordinator's.
    static let defaultLogin = "coordinator"

    /// Claude from any source: `claude`, `claude@own`, `claude@coordinator`.
    static func isClaude(_ what: String) -> Bool { what == "claude" || what.hasPrefix("claude@") }
    static func claudeSource(_ what: String) -> String? { what.hasPrefix("claude@") ? String(what.dropFirst("claude@".count)) : nil }

    /// The host's agents and my own sandbox projects always have my Claude: only its source is listed.
    static func alwaysClaude(_ to: String) -> Bool { to == "host" || (to.hasPrefix("project:") && !to.contains("/")) }

    /// A target's list: Everyone's, then its person's, then its own, each item with its sources.
    /// The host's agents take only their own entries.
    func list(_ to: String) -> [JSON] {
        let host = to == "host"
        var levels: [(source: String, to: String)] = host ? [("project", "host")] : [("everyone", "everyone")]
        let project = to.hasPrefix("project:")
        let always = Self.alwaysClaude(to)
        if to.hasPrefix("person:") { levels.append(("person", to)) }
        if project {
            let name = to.dropFirst("project:".count)
            if let slash = name.firstIndex(of: "/") { levels.append(("person", "person:" + name[..<slash])) }
            levels.append(("project", to))
        }
        let own = levels.last!.source
        var order: [String] = []
        var sources: [String: [String]] = [:]
        // Claude's: the narrowest level that names a source wins.
        var claude: String?
        for level in levels {
            for entry in entries where entry.to == level.to {
                if project && entry.what == "voice" { continue }
                let isClaude = Self.isClaude(entry.what)
                // My own projects' and agents' Claude source is their own, never Everyone's.
                if isClaude && always && level.source != own { continue }
                let key = isClaude ? "claude" : entry.what
                if isClaude && (claude == nil || Self.claudeSource(entry.what) != nil) { claude = entry.what }
                if sources[key] == nil { order.append(key) }
                if !(sources[key] ?? []).contains(level.source) { sources[key, default: []].append(level.source) }
            }
        }
        let login = self.login(to, named: claude.flatMap(Self.claudeSource))
        let items = order.compactMap { key -> (Int, String, JSON)? in
            if key == "claude" {
                if always { return nil }
                let from = sources[key] ?? []
                let item: JSON = [
                    "what": .string(claude ?? key), "kind": "claude", "title": "Claude", "detail": .string(Self.claudeDetail(login)),
                    "sources": .array(from.map(JSON.string)), "here": .bool(from.contains(own)), "state": "ok",
                    "restart": .array((restarts[to] ?? []).map(JSON.string)), "login": login,
                ]
                return (0, "claude", item)
            }
            let known = catalog[key] ?? (String(key.split(separator: ":").first ?? ""), key, "")
            let from = sources[key] ?? []
            // Codex's and Google's logins come from the target's Claude source.
            let detail = key == "codex" || key == "agy" ? Self.loginDetail(key, login) : known.detail
            let item: JSON = [
                "what": .string(key), "kind": .string(known.kind), "title": .string(known.title), "detail": .string(detail),
                "sources": .array(from.map(JSON.string)), "here": .bool(from.contains(own)), "state": "ok", "restart": [],
            ]
            return (Self.kindOrder.firstIndex(of: known.kind) ?? 99, known.title.lowercased(), item)
        }
        var list = items.sorted { ($0.0, $0.1) < ($1.0, $1.1) }.map(\.2)
        if always {
            list.insert([
                "what": "claude", "kind": "claude", "title": "Claude", "detail": .string(Self.claudeDetail(login)),
                "sources": [], "here": false, "always": true, "state": "ok", "restart": [], "login": login,
            ], at: 0)
        }
        return list
    }

    /// A Claude item's `login`: the mock's worker is joined to a coordinator, so there is a choice.
    func login(_ to: String, named: String?) -> JSON {
        var login: [String: JSON] = ["uses": .string(named ?? Self.defaultLogin), "default": .string(Self.defaultLogin), "choose": true]
        if let here = entries.first(where: { $0.to == to && Self.isClaude($0.what) }).flatMap({ Self.claudeSource($0.what) }) {
            login["here"] = .string(here)
        }
        return .object(login)
    }

    static func claudeDetail(_ login: JSON) -> String {
        login["uses"].string == "own" ? "Your login, from this worker" : "Your login, from the coordinator"
    }

    /// Codex's or Antigravity's detail, from the target's Claude source.
    static func loginDetail(_ key: String, _ login: JSON) -> String {
        "Your \(key == "codex" ? "ChatGPT" : "Google") login, from \(login["uses"].string == "own" ? "this worker" : "the coordinator")"
    }

    /// The first three titles, `N more`, then the projects they own.
    static func line(_ items: [JSON], projects: Int = 0) -> String {
        let titles = items.compactMap { $0["title"].string }
        var parts = Array(titles.prefix(3))
        if titles.count > 3 { parts.append("\(titles.count - 3) more") }
        if projects > 0 { parts.append(projects == 1 ? "1 project" : "\(projects) projects") }
        return parts.joined(separator: " · ")
    }

    /// Every list and line worked out again from the entries.
    func resolve() {
        let everyone = list("everyone")
        overview["everyone"] = ["sharing": .array(everyone), "line": .string(Self.line(everyone))]
        overview["people"] = .array(people.map { person in
            var person = person
            let name = person["name"]?.string ?? ""
            let sharing = list("person:\(name)")
            person["sharing"] = .array(sharing)
            let theirs = (person["projects"]?.array ?? []).filter { $0["owner"].string == name }.compactMap { $0["name"].string }
            var projects: [String: JSON] = [:]
            for project in theirs { projects[project] = .array(list("project:\(name)/\(project)")) }
            person["project_sharing"] = .object(projects)
            person["line"] = .string(Self.line(sharing, projects: theirs.count))
            return .object(person)
        })
        var lists: [String: JSON] = [:]
        for project in myProjects where project["sandbox"]?.bool == true {
            if let name = project["name"]?.string { lists[name] = .array(list("project:\(name)")) }
        }
        overview["projects"] = .object(lists)
        overview["host"] = ["sharing": .array(list("host"))]
        var me = Self.object(overview["me"] ?? .null)
        let shared = myProjects.filter { !($0["shared_with"]?.array ?? []).isEmpty }
        let with = Array(Set(shared.flatMap { ($0["shared_with"]?.array ?? []).compactMap { $0["display_name"].string } })).sorted()
        var line = myProjects.count == 1 ? "1 project" : "\(myProjects.count) projects"
        if !shared.isEmpty { line += " · \(shared.count) shared with " + (with.count == 1 ? with[0] : "\(with.count) people") }
        me["line"] = .string(line)
        overview["me"] = .object(me)
    }

    func announce(_ socket: MockSocket) { socket.event(["type": "people_overview", "value": .object(overview)]) }

    // MARK: Requests

    /// Answers the people and sharing methods of the contract, and share changes of the fixture's projects.
    func handle(
        _ type: String, _ action: String?, _ args: JSON, _ ok: @escaping (JSON) -> Void, _ fail: @escaping (String, String) -> Void,
        _ socket: MockSocket
    ) -> Bool {
        let name = args["name"].string ?? ""
        switch (type, action) {
        case ("people", "overview"): ok(.object(overview))
        case ("people", "connect"):
            guard person(name) != nil else { fail("unknown", "No such person."); break }
            var card = Self.object(fixture["connect"][name])
            if card.isEmpty {
                let url = "https://vendetta-\(name).example.ts.net/"
                card = ["url": .string(url), "code": "7HN-4WD", "qr": .string("\(url)#pair=7HN-4WD"), "invite": .string("Open \(url) and enter 7HN-4WD.")]
            }
            card["expires_ms"] = .number((Date().timeIntervalSince1970 * 1000 + 600_000).rounded())
            ok(.object(card))
        case ("people", "rename"):
            guard person(name) != nil else { fail("unknown", "No such person."); break }
            let display = args["display_name"].string ?? ""
            updatePerson(name) { $0["display_name"] = .string(display) }
            ok(["name": .string(name), "display_name": .string(display)])
            announce(socket)
        case ("people", "master"):
            guard person(name) != nil else { fail("unknown", "No such person."); break }
            updatePerson(name) { $0["master"] = args["on"] }
            ok(["job": .string(job())])
            announce(socket)
        case ("people", "update"):
            updatePerson(name) { $0["outdated"] = false }
            ok(["job": .string(job())])
            announce(socket)
        case ("people", "remove_plan"):
            guard let found = person(name) else { fail("unknown", "No such person."); break }
            let display = found["display_name"]?.string ?? name
            ok(["plan": .string("plan-\(name)"), "lines": [
                .string("\(display)'s folder goes: their chats, paired devices, and their sandbox projects."),
                .string("Their Vendetta and the services that run it"),
                .string("Shares to and from \(display), and what you share with them"),
            ]])
        case ("people", "remove"):
            let target = (args["plan"].string ?? "").replacingOccurrences(of: "plan-", with: "")
            guard person(target) != nil else { fail("changed", "What removing them takes changed; review it again."); break }
            ok(["job": .string(job())])
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64(Self.stepSeconds * 1_000_000_000))
                self.entries.removeAll { $0.to == "person:\(target)" || $0.to.hasPrefix("project:\(target)/") }
                self.overview["people"] = .array(self.people.filter { $0["name"]?.string != target }.map(JSON.object))
                self.updateMine { projects in
                    for index in projects.indices {
                        projects[index]["shared_with"] = .array((projects[index]["shared_with"]?.array ?? []).filter { $0["person"].string != target })
                    }
                }
                self.resolve()
                self.announce(socket)
            }
        case ("people", "add"):
            add(name, display: args["display_name"].string, ok, fail, socket)
        case ("sharing", "set"):
            set(args, ok, fail, socket)
        case ("sharing", "login"):
            setLogin(args, ok, fail, socket)
        case ("sharing", "sources"):
            let to = args["to"].string ?? "", kind = args["kind"].string ?? ""
            let current = list(to)
            let known = fixture["sources"][to][kind].array ?? fixture["sources"]["everyone"][kind].array ?? []
            ok(["plugin": "running", "items": .array(known.map { source in
                var source = Self.object(source)
                let item = current.first { $0["what"].string == source["what"]?.string }
                source["on"] = .bool(item != nil)
                source["sources"] = item?["sources"] ?? []
                return .object(source)
            })])
        case ("sharing", "search"):
            let query = (args["query"].string ?? "").lowercased(), to = args["to"].string ?? ""
            let current = Set(list(to).compactMap { $0["what"].string })
            ok(["items": .array((fixture["search"].array ?? []).filter { ($0["title"].string ?? "").lowercased().contains(query) }.map { hit in
                var hit = Self.object(hit)
                hit["on"] = .bool(current.contains(hit["what"]?.string ?? ""))
                return .object(hit)
            })])
        case ("shares", "share"):
            let project = args["project"].string ?? "", to = args["person"].string ?? ""
            guard myProjects.contains(where: { $0["name"]?.string == project }), let found = person(to) else { return false }
            guard myProjects.first(where: { $0["name"]?.string == project })?["sandbox"]?.bool == true else {
                fail("not_sandbox", "Only a sandbox project can be shared."); break
            }
            let id = "s-\(project)-\(to)"
            updateMine { projects in
                for index in projects.indices where projects[index]["name"]?.string == project {
                    let shared: JSON = ["person": .string(to), "display_name": found["display_name"] ?? .string(to), "share": .string(id)]
                    projects[index]["shared_with"] = .array((projects[index]["shared_with"]?.array ?? []) + [shared])
                }
            }
            updatePerson(to) { person in
                let state = myProjects.first { $0["name"]?.string == project }?["state"] ?? .null
                person["projects"] = .array((person["projects"]?.array ?? []) + [["name": .string(project), "owner": "me", "share": .string(id), "state": state]])
            }
            resolve()
            ok(["id": .string(id)])
            announce(socket)
        case ("shares", "unshare"):
            let id = args["id"].string ?? ""
            guard myProjects.contains(where: { ($0["shared_with"]?.array ?? []).contains { $0["share"].string == id } }) else { return false }
            updateMine { projects in
                for index in projects.indices {
                    projects[index]["shared_with"] = .array((projects[index]["shared_with"]?.array ?? []).filter { $0["share"].string != id })
                }
            }
            for person in people {
                updatePerson(person["name"]?.string ?? "") { $0["projects"] = .array(($0["projects"]?.array ?? []).filter { $0["share"].string != id || $0["owner"].string != "me" }) }
            }
            resolve()
            ok([:])
            announce(socket)
        case ("shares", "leave"):
            let id = args["id"].string ?? ""
            guard let owner = people.first(where: { ($0["projects"]?.array ?? []).contains { $0["share"].string == id && $0["owner"].string != "me" } }) else {
                return false
            }
            updatePerson(owner["name"]?.string ?? "") { person in
                person["projects"] = .array((person["projects"]?.array ?? []).map { project in
                    guard project["share"].string == id else { return project }
                    var project = Self.object(project)
                    project["shared_with_me"] = false
                    project["share"] = nil
                    return .object(project)
                })
            }
            resolve()
            ok([:])
            announce(socket)
        default:
            return false
        }
        return true
    }

    func job() -> String {
        nextJob += 1
        return "job-\(nextJob)"
    }

    /// Whether `to` names Everyone, the host, a person, one of my projects, or one of a person's.
    func knownTarget(_ to: String) -> Bool {
        let project = to.hasPrefix("project:"), mine = project && !to.contains("/")
        let target = String(to.drop { $0 != ":" }.dropFirst())
        return to == "everyone" || to == "host"
            || (to.hasPrefix("person:") && person(target) != nil)
            || (mine && myProjects.contains { $0["name"]?.string == target })
            || (project && !mine && person(String(target.split(separator: "/")[0])) != nil)
    }

    private func set(_ args: JSON, _ ok: @escaping (JSON) -> Void, _ fail: @escaping (String, String) -> Void, _ socket: MockSocket) {
        let to = args["to"].string ?? "", what = args["what"].string ?? "", on = args["on"].bool ?? false
        let project = to.hasPrefix("project:"), mine = project && !to.contains("/")
        let claude = Self.isClaude(what)
        if (mine && what == "git") || (project && what == "voice") {
            return fail("sharing_not_here", "\(catalog[what]?.title ?? what) can't be shared on a project of yours.")
        }
        if to == "host" && !(claude || what.hasPrefix("skill:") || what.hasPrefix("mcp:") || what.hasPrefix("tool:")) {
            return fail("sharing_not_here", "Your own agents take skills, MCP tools, and Claude's source only.")
        }
        if to == "person:cleo" && what == "mcp:brave" && on { return fail("sharing_busy", "Sharing is being changed elsewhere; try again.") }
        if on && !claude && catalog[what] == nil { return fail("sharing_unknown", "You have no \(what).") }
        guard knownTarget(to) else { return fail("sharing_unknown", "No such person or project.") }
        let target = String(to.drop { $0 != ":" }.dropFirst())
        // Claude from any source is one entry; my own agents and projects always have it, so
        // plain `claude` there clears the source chosen.
        entries.removeAll { $0.to == to && ($0.what == what || (claude && Self.isClaude($0.what))) }
        if on && !(claude && Self.alwaysClaude(to) && what == "claude") { entries.append((to, what)) }
        if claude {
            // A running project takes Claude at its next restart.
            if to.hasPrefix("person:") {
                let running = (person(target)?["projects"]?.array ?? []).filter { $0["owner"].string == target && $0["state"].string == "running" }
                restarts[to] = running.compactMap { $0["name"].string }
            } else if project, !mine {
                let parts = target.split(separator: "/").map(String.init)
                let state = (person(parts[0])?["projects"]?.array ?? []).first { $0["name"].string == parts.last }?["state"].string
                restarts[to] = state == "running" ? [parts.last!] : []
            }
        }
        resolve()
        ok(["entry": ["to": .string(to), "what": .string(what)], "on": .bool(on)])
        announce(socket)
    }

    /// `sharing` `login`: where `to`'s Claude login comes from, named on its own entry. A target
    /// with its own Claude entry gets the source replaced; one that inherits Claude gets an entry
    /// naming it; `default` drops the source, and on the host or my own projects the entry.
    private func setLogin(_ args: JSON, _ ok: @escaping (JSON) -> Void, _ fail: @escaping (String, String) -> Void, _ socket: MockSocket) {
        let to = args["to"].string ?? "", login = args["login"].string ?? ""
        guard ["own", "coordinator", "default"].contains(login) else {
            return fail("sharing_unknown", "Claude's source is own or coordinator, not \"\(login)\".")
        }
        guard knownTarget(to) else { return fail("sharing_unknown", "No such person or project.") }
        let source = login == "default" ? nil : login
        let what = source.map { "claude@\($0)" } ?? "claude"
        let own = entries.firstIndex { $0.to == to && Self.isClaude($0.what) }
        if source == nil && Self.alwaysClaude(to) {
            entries.removeAll { $0.to == to && Self.isClaude($0.what) }
        } else if let own {
            entries[own].what = what
        } else if source != nil {
            entries.append((to, what))
        }
        resolve()
        ok(["entry": ["to": .string(to), "what": .string(what)], "login": .string(login)])
        announce(socket)
    }

    private func add(
        _ name: String, display: String?, _ ok: @escaping (JSON) -> Void, _ fail: @escaping (String, String) -> Void, _ socket: MockSocket
    ) {
        guard personNameProblem(name) == nil else { return fail("invalid", "Lowercase letters, digits, dashes, and underscores, starting with a letter.") }
        let display = display.flatMap { $0.isEmpty ? nil : $0 } ?? name.prefix(1).uppercased() + name.dropFirst()
        let retry = person(name)?["setup"]?["state"].string == "failed"
        if person(name) != nil && !retry { return fail("exists", "\(name) already exists.") }
        let id = job()
        let failAt = failStep
        failStep = nil
        if !retry {
            overview["people"] = .array(people.map(JSON.object) + [[
                "name": .string(name), "display_name": .string(display), "status": "setting_up", "outdated": false, "master": true,
                "master_off_confirm": person("ana")?["master_off_confirm"] ?? "",
                "address": ["state": "offline", "url": .string("https://vendetta-\(name).example.ts.net/")],
                "fix": .null, "account": .null, "projects": [], "line": "",
            ]])
            for what in ["claude", "git", "voice"] { entries.append(("person:\(name)", what)) }
        }
        updatePerson(name) { $0["status"] = "setting_up"; $0["setup"] = ["job": .string(id), "step": "record", "state": "running"] }
        resolve()
        ok(["job": .string(id)])
        announce(socket)
        Task { @MainActor in
            for step in MockSharing.addSteps {
                try? await Task.sleep(nanoseconds: UInt64(Self.stepSeconds * 1_000_000_000))
                if failAt == step {
                    self.updatePerson(name) {
                        $0["setup"] = ["job": .string(id), "step": .string(step), "state": "failed", "error": .string("\(step): exit status 1\npodman build: no space left on device")]
                    }
                    self.announce(socket)
                    return
                }
                self.updatePerson(name) { $0["setup"] = ["job": .string(id), "step": .string(step), "state": "running"] }
                self.announce(socket)
            }
            try? await Task.sleep(nanoseconds: UInt64(Self.stepSeconds * 1_000_000_000))
            self.updatePerson(name) {
                $0["status"] = "online"
                $0["setup"] = .null
                $0["address"] = ["state": "live", "url": .string("https://vendetta-\(name).example.ts.net/")]
            }
            self.resolve()
            self.announce(socket)
        }
    }
}

#endif
