import Foundation
import VendettaKit

#if DEBUG

/// The mock's shared chats, as web/mock/sharing.ts has them: this device's person
/// is Georgi; Ana shares her sandbox project recipes and Boris his trip, his
/// Vendetta out of reach; Georgi shares groceries with Ana and garden with Boris.
/// People and shares are managed with the CLI; the app shows the chats, their
/// markers, and the notes between people.
/// Off unless `-UITestSharing` (or MUX_SHARING) is given, so the other fixtures
/// stay as they are. More launch arguments (or MUX_NOT_ADMIN, MUX_PEER,
/// MUX_REVOKE_AFTER, MUX_PROMPT_AFTER, MUX_NOTE_AFTER), for screens:
///   -UITestNotAdmin               the device's person is not the admin
///   -UITestPeer ana=unreachable   a person's link at launch, and after another `=` another name, such as a long one
///   -UITestRevokeAfter 4          Ana ends the recipes share after 4 seconds
///   -UITestPromptAfter 4          Ana prompts Grocery list after 4 seconds
///   -UITestNoteAfter 4            Ana writes Georgi a note in Grocery list after 4 seconds
final class MockSharing: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockSharing()

    /// Tests turn the mock's sharing on without a launch argument.
    nonisolated(unsafe) static var testing = false

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestSharing") || ProcessInfo.processInfo.environment["MUX_SHARING"] != nil
    }

    let base = (Date().timeIntervalSince1970 * 1000).rounded()
    let minute = 60_000.0
    var admin = !ProcessInfo.processInfo.arguments.contains("-UITestNotAdmin")
        && ProcessInfo.processInfo.environment["MUX_NOT_ADMIN"] == nil
    var people: [[String: JSON]] = []
    var given: [[String: JSON]] = []
    var received: [[String: JSON]] = []
    /// Received chats: their share and sharer.
    var sharedTopics: [String: (share: String, person: String)] = [:]
    /// Received chats' titles, states, and groups, in order.
    var receivedTopics: [(id: String, title: String, state: String, group: String)] = []
    var receivedGroups: [JSON] = []
    var scheduled = false
    /// The garden project of Georgi's: its group and chat exist only in this world.
    var gardenGroup: JSON { ["id": "g-garden", "name": "garden", "sandbox": gardenSandbox] }
    /// Garden's sandbox as its chat and group carry it.
    let gardenSandbox: JSON = ["name": "garden", "state": "stopped"]

    init() { world() }

    /// A launch argument's value, else the environment's (isim passes only the environment).
    static func option(_ argument: String, _ variable: String) -> String? {
        UITestScenario.argument(argument) ?? ProcessInfo.processInfo.environment[variable]
    }

    func world() {
        scheduled = false
        people = [
            ["name": "georgi", "display_name": "Georgi", "me": true, "state": "linked"],
            ["name": "ana", "display_name": "Ana", "me": false, "state": "linked"],
            ["name": "boris", "display_name": "Boris", "me": false, "state": "unreachable"],
        ]
        let peer = (MockSharing.option("-UITestPeer", "MUX_PEER") ?? "").split(separator: "=").map(String.init)
        if peer.count > 1 { setLink(peer[0], peer[1]) }
        given = [
            ["id": "s-groceries", "project": "groceries", "person": "ana", "name": "Ana"],
            ["id": "s-garden", "project": "garden", "person": "boris", "name": "Boris"],
        ]
        received = [
            ["id": "r-ana-recipes", "project": "recipes", "group": "g-peer-ana-recipes", "person": "ana", "by": "Ana"],
            ["id": "r-boris-trip", "project": "trip", "group": "g-peer-boris-trip", "person": "boris", "by": "Boris"],
            // Shared before any agent ran in it: listed all the same.
            ["id": "r-ana-qa-hello", "project": "qa-hello", "group": "g-peer-ana-qa-hello", "person": "ana", "by": "Ana"],
        ]
        receivedGroups = [
            ["id": "g-peer-ana-recipes", "name": "recipes", "shared_by": "Ana", "sandbox": ["name": "recipes", "state": "running"]],
            ["id": "g-peer-boris-trip", "name": "trip", "shared_by": "Boris", "sandbox": ["name": "trip", "state": "running"]],
            ["id": "g-peer-ana-qa-hello", "name": "qa-hello", "shared_by": "Ana"],
        ]
        if peer.count > 2 {
            for index in received.indices where received[index]["person"]?.string == peer[0] { received[index]["by"] = .string(peer[2]) }
        }
        receivedTopics = [
            ("ts1", "Meal plan", "idle", "g-peer-ana-recipes"), ("ts2", "Shopping list", "running", "g-peer-ana-recipes"),
            ("ts3", "Trip notes", "idle", "g-peer-boris-trip"),
        ]
        sharedTopics = [
            "ts1": ("r-ana-recipes", "ana"), "ts2": ("r-ana-recipes", "ana"), "ts3": ("r-boris-trip", "boris"),
        ]
    }

    // MARK: Lookups

    func stateOf(_ name: String) -> String { people.first { $0["name"]?.string == name }?["state"]?.string ?? "unreachable" }

    func setLink(_ name: String, _ state: String) {
        for index in people.indices where people[index]["name"]?.string == name { people[index]["state"] = .string(state) }
    }

    func receivedShare(topic: String) -> [String: JSON]? {
        sharedTopics[topic].flatMap { entry in received.first { $0["id"]?.string == entry.share } }
    }

    // MARK: Snapshot

    var groups: [JSON] {
        guard Self.on else { return [] }
        let live = Set(received.compactMap { $0["group"]?.string })
        // Each received project says whether its sharer answers, chats or none.
        return [gardenGroup] + receivedGroups.filter { live.contains($0["id"].string ?? "") }.map { group in
            guard case .object(var fields) = group else { return group }
            let share = received.first { $0["group"]?.string == group["id"].string }
            fields["shared_by"] = share?["by"]
            fields["shared_state"] = .string(stateOf(share?["person"]?.string ?? ""))
            return .object(fields)
        }
    }

    /// The sandbox Georgi's chats of groceries run in, as the group carries it.
    func groupSandbox(_ id: String) -> JSON? {
        Self.on && id == "g-groceries" ? ["name": "groceries", "state": "running"] : nil
    }

    func topics(_ make: (String, String, String, String) -> JSON) -> [JSON] {
        guard Self.on else { return [] }
        var all = [make("t-garden", "Watering schedule", "exited", "g-garden")]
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
        // What she sends with her words, a photo and a voice note.
        all.append(message(
            313, "ts2", "owner", -24, "This is what the fridge still has.",
            ["kind": "image", "blobs": [chart], "origin": ana(["kind": "app"]), "history": true]))
        all.append(message(
            314, "ts2", "owner", -23, "",
            ["kind": "voice", "blobs": [["id": "b-voice-refactor", "mime": "audio/mp4", "size": 24000, "duration": 6]],
             "transcript": "We're out of olive oil, and I need six lemons for Saturday.", "origin": ana(["kind": "app"]), "history": true]))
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

    /// Ana's ended conversation in recipes, whose chat is gone: history and the overview alone list it.
    func ended(now: Double) -> [JSON] {
        guard Self.on, let share = received.first(where: { $0["id"]?.string == "r-ana-recipes" }) else { return [] }
        return [[
            "id": "h-peer-soups", "title": "Freezer soups", "provider": "claude", "project": "recipes", "state": "exited", "detail": "",
            "updated_ms": .number(now - 3 * 3_600_000), "conversation_key": "conv-peer-soups", "muted": false, "kept": false, "ephemeral": false,
            "shared": ["by": share["by"] ?? "", "state": .string(stateOf("ana"))], "sandbox": ["name": "recipes", "state": "running"],
        ]]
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
        let sharerOnly: Set<String> = ["stop", "force_stop", "restart", "delete", "rename", "keep", "ephemeral", "avatar", "assign", "release", "managers"]
        let action = frame["action"].string ?? ""
        if shared.contains(action) { return refusal(topic) }
        if sharerOnly.contains(action) {
            if let key = args["conversation_key"].string, let entry = ended(now: base).first(where: { $0["conversation_key"].string == key }) {
                return ("sharer_only", "Only \(entry["shared"]["by"].string ?? ""), who shares this project, can do that.")
            }
            return refusal(topic, sharerOnly: true)
        }
        return nil
    }

    /// A chat started in a received shared project joins it.
    func adopt(_ topic: String, title: String, group: String) {
        guard let share = received.first(where: { $0["group"]?.string == group }) else { return }
        sharedTopics[topic] = (share["id"]?.string ?? "", share["person"]?.string ?? "")
        receivedTopics.append((topic, title, "idle", group))
    }

    // MARK: Events

    /// A received share ends: its chats go, as topic_deleted.
    func endReceived(_ socket: MockSocket, _ id: String) {
        received.removeAll { $0["id"]?.string == id }
        for (topic, entry) in sharedTopics where entry.share == id {
            sharedTopics[topic] = nil
            socket.event(["type": "topic_deleted", "topic": .string(topic)])
        }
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

    /// Answers `notes`; false for any other frame.
    func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard frame["type"] == "notes" else { return false }
        let action = frame["action"].string
        func reply(_ body: [String: JSON]) {
            var out: [String: JSON] = ["type": "notes_result", "request": frame["request"]]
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
            fail("not_shared", "Only a shared chat has notes between people.")
            return true
        }
        notes(frame["args"], action, ok, fail, socket)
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
}

#endif
