import Foundation
import VendettaKit

/// What a group's screens say that never changes.
enum GroupWords {
    static let kit = groupWords()
}

/// A chat of several agents and people: making one, and changing who is in it and what each is asked. What it became comes
/// with the chat's own event.
extension AppModel {
    /// What `changeGroup` asks for.
    enum GroupChange {
        case add(agent: String)
        /// `all`: they read what was said so far, too.
        case addPerson(String, all: Bool)
        /// Out of a group another keeps.
        case leave
        case remove(UInt32)
        case rename(UInt32, String)
        /// Lets a held ask go, or asks again after one ended without an answer.
        case askAgain(VendettaKit.AskLine)
        case cancel(VendettaKit.AskLine)
        /// Ends what one agent does for the group; all of them is `interrupt(topic:)`.
        case stop(UInt32)

        var action: String {
            switch self {
            case .add: "group_add"
            case .addPerson: "group_add_person"
            case .leave: "group_leave"
            case .remove: "group_remove"
            case .rename: "group_rename_member"
            case .askAgain: "group_ask_again"
            case .cancel: "group_cancel_ask"
            case .stop: "interrupt"
            }
        }

        var args: [String: JSON] {
            switch self {
            case .add(let agent): ["agent": .string(agent)]
            case .addPerson(let person, let all): ["person": .string(person), "all": .bool(all)]
            case .leave: [:]
            case .remove(let no), .stop(let no): ["no": .number(Double(no))]
            case .rename(let no, let name): ["no": .number(Double(no)), "name": .string(name)]
            case .askAgain(let ask), .cancel(let ask): ["row": .number(Double(ask.row)), "no": .number(Double(ask.member))]
            }
        }
    }

    /// Makes a group of `agents`, each by its chat, and opens it; else why not. Its `id` is made here, so asked
    /// again it is the same group.
    func createGroup(_ id: String, title: String, agents: [(topic: String, name: String)]) async -> String? {
        let asked = here()
        let joining = agents.map { JSON.object(["topic": .string($0.topic), "name": .string($0.name)]) }
        let outcome = await request(
            "agents", "group_create", ["group": .string(id), "title": .string(title), "agents": .array(joining)], timeout: 60)
        switch outcome {
        case .done(let value):
            Haptics.success()
            groupIds.made(id)
            if let topic = value["topic"].string {
                opening = (topic, asked)
                openCreated()
            }
            return nil
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            return message
        }
    }

    /// What goes, and what stays: a group alone takes no conversation of an agent with it.
    func deletionMessage(_ deletions: [AgentDeletion]) -> String {
        let group = deletions.count == 1 && listing.topics[deletions[0].id]?.groupChat != nil
        return group ? GroupWords.kit.deleting : AgentDeletion.message(deletions)
    }

    /// Whom the owner can add to the group, as the server answers; else why that can't be read.
    func groupPeople(_ topic: String) async -> Result<JSON, GroupPeopleError> {
        switch await request("agents", "group_people", ["topic": .string(topic)], timeout: 30) {
        case .done(let value): .success(value)
        case .failed(let message), .uncertain(let message): .failure(GroupPeopleError(says: message))
        }
    }

    @discardableResult
    func changeGroup(_ topic: String, _ change: GroupChange) async -> Bool {
        var args = change.args
        args["topic"] = .string(topic)
        let outcome = await request("agents", change.action, .object(args), timeout: 30)
        if case .done = outcome {
            Haptics.success()
            return true
        }
        Haptics.error()
        say(change.action, outcome)
        return false
    }
}

struct GroupPeopleError: Error { var says: String }

/// The groups New chat asked for: the same choice again is the same group, however often the answer is lost or its
/// agents' titles change or its form is closed, and another is another.
struct GroupIds {
    private var ids: [[String?]: String] = [:]

    /// It was made: the same choice is another group next time.
    mutating func made(_ id: String) { ids = ids.filter { $0.value != id } }

    /// `title` and each agent's name as typed; empty where the app fills it in.
    mutating func id(title: String, agents: [(topic: String, typed: String)]) -> String {
        func typed(_ text: String) -> String? {
            let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return text.isEmpty ? nil : text
        }
        let chosen = [typed(title)] + agents.flatMap { [$0.topic, typed($0.typed)] }
        if let id = ids[chosen] { return id }
        let id = (0..<8).map { _ in String(format: "%02x", UInt8.random(in: .min ... .max)) }.joined()
        ids[chosen] = id
        return id
    }
}
