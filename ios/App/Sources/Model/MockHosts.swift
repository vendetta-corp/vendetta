import Foundation
import VendettaKit

#if DEBUG

// MARK: A world of sandboxes on other computers

/// `MUX_HOSTS=1` serves this world in place of the mock's own: two computers, desk and attic, whose
/// sandboxes run on the hosts lab and garage. `MUX_HOSTS=long` names them all at 25 characters and
/// more, the hosts and the computers alike but for their last letters. Two chats differ only in
/// their host, and two only in their computer. `MUX_HOSTS=alone` has no hosts: every sandbox is on its
/// own computer.
enum MockHosts {
    nonisolated(unsafe) static let mode = ProcessInfo.processInfo.environment["MUX_HOSTS"]
    static var on: Bool { mode != nil }
    static var long: Bool { mode == "long" }
    static var alone: Bool { mode == "alone" }
    static var away: Bool { ProcessInfo.processInfo.environment["MUX_HOST_AWAY"] == "1" }
    /// Its sandboxes are made on lab, and offered in place of the hosts.
    static var made: Bool { ProcessInfo.processInfo.environment["MUX_HOST_MADE"] == "1" }
    /// `stopped` with its chat ended, or `unavailable`, `unreachable`, `updating` under it.
    static let gardenState = ProcessInfo.processInfo.environment["MUX_GARDEN"] ?? "stopped"
    static var gardenWhy: String? {
        switch gardenState {
        case "unavailable": "podman isn't running on \(lab)"
        case "unreachable": "\(lab) doesn't answer"
        case "stopped": "\(garden) ran out of its 8 GB of memory"
        default: nil
        }
    }

    static var desk: String { long ? "workshop-downstairs-linux-01" : "desk" }
    static var attic: String { long ? "workshop-downstairs-linux-02" : "attic" }
    static var lab: String { long ? "rack-2-east-basement-node-a" : "lab" }
    static var garage: String { long ? "rack-2-east-basement-node-b" : "garage" }
    static var groceries: String { long ? "groceries-planner-and-pantry" : "groceries" }
    static var garden: String { long ? "garden-irrigation-controller" : "garden" }
    static var recipes: String { long ? "grandmas-recipes-scanned-2026" : "recipes" }
    static var receipts: String { long ? "household-receipts-and-taxes" : "receipts" }
    static var notes: String { long ? "workshop-notes-and-drawings" : "notes" }

    struct Chat {
        var id: String
        var title: String
        var state = "idle"
        var project: String
        /// It runs on attic, not desk.
        var attic = false
        /// Its sandbox runs on another computer.
        var host: String?
        var sandboxState: String? = "running"
        /// Why it is not running, as the worker says it.
        var why: String?
        var branch = "main"
        var asked: String
        var told: String
        var minutes: Double
    }

    static var chats: [Chat] {
        [
            Chat(
                id: "h-week", title: "Plan the week's groceries", state: "running", project: groceries, host: lab,
                branch: long ? "meal-plan-for-the-long-weekend" : "meal-plan",
                asked: "Plan five dinners from what is in the pantry.", told: "Reading the pantry list first.", minutes: 3),
            Chat(
                id: "h-prices", title: "Compare the shops' prices", project: groceries, host: garage,
                asked: "Which shop is cheapest for the list?", told: "The market on the corner, by 4.20.", minutes: 12),
            Chat(
                id: "h-stock", title: "Count the pantry", project: groceries, attic: true, host: lab,
                asked: "What is running low?", told: "Rice, olive oil and coffee.", minutes: 25),
            Chat(
                id: "h-garden", title: "Water the seedlings", state: gardenState == "stopped" ? "exited" : "idle", project: garden, host: lab,
                sandboxState: gardenState, why: gardenWhy,
                asked: "Water the seedlings every other day.", told: "The timer runs every other day at 07:00.", minutes: 48),
            Chat(
                id: "h-recipes", title: "Scan the recipe cards", project: recipes, host: garage, sandboxState: alone ? "unreachable" : "starting",
                why: "\(garage) is pulling the sandbox's image, 2.1 of 3.4 GB",
                asked: "Read the cards I photographed.", told: "Twelve cards read, three are blurred.", minutes: 61),
            Chat(
                id: "h-receipts", title: "Sort the receipts", project: receipts,
                asked: "Sort last month's receipts.", told: "Sorted into food, tools and travel.", minutes: 75),
            Chat(
                id: "h-notes", title: "Tidy the workshop notes", project: notes, attic: true, sandboxState: nil,
                asked: "Tidy the notes.", told: "Grouped by tool, oldest last.", minutes: 90),
        ]
    }

    static func chat(_ id: String) -> Chat? { on ? chats.first { $0.id == id } : nil }

    /// A chat's sandbox as the app plugin gives it.
    static func sandbox(_ id: String) -> JSON? {
        guard let chat = chat(id), let state = chat.sandboxState else { return nil }
        var sandbox: [String: JSON] = ["name": .string(chat.project), "state": .string(state)]
        if let host = chat.host, !alone { sandbox["host"] = .string(host) }
        if let why = chat.why, !alone { sandbox["reason"] = .string(why) }
        return .object(sandbox)
    }

    static func topics() -> [JSON] {
        [MockSocket.topic("t-master", "Master", "idle", group: "g-master", master: true)]
            + chats.map { chat in
                guard case .object(var topic) = MockSocket.topic(chat.id, chat.title, chat.state, group: "g-x-\(chat.project)") else { return .null }
                topic["sandbox"] = sandbox(chat.id)
                topic["checkout"] = [
                    "place": .string(chat.sandboxState == nil ? "host" : chat.project), "path": .string("/home/me/projects/\(chat.project)"),
                    "name": .string(chat.project), "branch": .string(chat.branch), "cwd": .string("~/projects/\(chat.project)"),
                ]
                return .object(topic)
            }
    }

    static func groups() -> [JSON] {
        [["id": "g-master", "name": "Chats"]]
            + [groceries, garden, recipes, receipts, notes].map { project in
                var group: [String: JSON] = ["id": .string("g-x-\(project)"), "name": .string(project)]
                // A project's group says how its sandbox is; one whose chats run in several says none.
                let own = chats.filter { $0.project == project }
                if let first = own.first, alone || own.count == 1 { group["sandbox"] = sandbox(first.id) }
                return .object(group)
            }
    }

    static func messages(_ message: (Int, String?, String, Double, String, [String: JSON]) -> JSON) -> [JSON] {
        [message(1, "t-master", "agent", 1, "Good morning. Seven agents, all quiet.", ["format": "markdown"])]
            + chats.enumerated().flatMap { index, chat in
                [
                    message(10 + index * 2, chat.id, "owner", 9 - chat.minutes, chat.asked, [:]),
                    message(11 + index * 2, chat.id, "agent", 10 - chat.minutes, chat.told, ["format": "markdown"]),
                ]
            }
    }

    static func peek(_ chat: Chat, now: Double) -> [JSON] {
        [
            ["owner": true, "response": false, "text": .string(chat.asked), "ts_ms": .number(now - (chat.minutes + 1) * 60_000)],
            ["owner": false, "response": .bool(chat.state == "running"), "text": .string(chat.told), "ts_ms": .number(now - chat.minutes * 60_000)],
        ]
    }

    static func history(now: Double) -> [JSON] {
        chats.map { chat in
            var entry: [String: JSON] = [
                "id": .string("h-\(chat.id)"), "title": .string(chat.title), "provider": "claude", "project": .string(chat.project),
                "state": .string(chat.state), "updated_ms": .number(now - chat.minutes * 60_000), "topic": .string(chat.id),
                "conversation_key": .string("conv-\(chat.id)"), "kept": false, "ephemeral": false,
                "worker": MockFleet.worker(of: ["id": .string(chat.id)]),
            ]
            entry["sandbox"] = sandbox(chat.id)
            return .object(entry)
        }
    }

    /// The projects a new agent starts in: one with no sandbox yet, one in the sandbox it has, one
    /// whose sandbox is stopped, and a folder without git.
    static func records() -> [MockSocket.MockRecord] {
        func folder(_ name: String) -> String { "/home/me/projects/\(name)" }
        func record(_ id: String, _ name: String, _ color: Int, _ at: String, _ places: [MockSocket.MockPlace]) -> MockSocket.MockRecord {
            MockSocket.MockRecord(id: id, name: name, color: color, defaultPlace: at, places: places, checkouts: [(folder(name), name)])
        }
        return [
            record("chats", Kit.constants.chats, 0, "host", [MockSocket.MockPlace(place: "host", checkout: "/home/me/.local/share/vendetta/chats")]),
            made
                ? record(
                    "git:https://forge.example/me/\(groceries)", groceries, 2, "host",
                    [
                        MockSocket.MockPlace(place: "host", checkout: folder(groceries)),
                        MockSocket.MockPlace(place: attic, kind: "host", clonable: true),
                        MockSocket.MockPlace(place: groceries, kind: "sandbox", host: lab, checkout: folder(groceries)),
                        MockSocket.MockPlace(place: "\(attic)/\(groceries)", kind: "sandbox", on: attic, host: lab, checkout: folder(groceries)),
                    ])
                : record(
                "git:https://forge.example/me/\(groceries)", groceries, 2, "host",
                [
                    MockSocket.MockPlace(place: "host", checkout: folder(groceries)),
                    MockSocket.MockPlace(place: attic, kind: "host", clonable: true),
                    MockSocket.MockPlace(place: groceries, kind: "sandbox", besideHosts: !alone, clonable: true),
                    // MUX_HOST_AWAY=1: lab doesn't answer.
                    away
                        ? MockSocket.MockPlace(place: "\(groceries)@\(lab)", kind: "sandbox", host: lab, refused: "worker_unreachable", reason: "\(lab) doesn't answer")
                        : MockSocket.MockPlace(place: "\(groceries)@\(lab)", kind: "sandbox", host: lab, clonable: true),
                    MockSocket.MockPlace(place: "\(groceries)@\(garage)", kind: "sandbox", host: garage, clonable: true),
                ].filter { !alone || $0.host == nil }),
            record("local:\(garden):/work", garden, 7, garden, [MockSocket.MockPlace(place: garden, kind: "sandbox", host: alone ? nil : lab, checkout: folder(garden))]),
            record("local:\(folder(notes))", notes, 5, "host", [MockSocket.MockPlace(place: "host", checkout: folder(notes))]),
        ]
    }
}

#endif
