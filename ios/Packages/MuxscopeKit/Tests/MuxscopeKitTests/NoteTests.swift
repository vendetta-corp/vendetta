import Foundation
import XCTest

@testable import MuxscopeKit

/// Notes between the people of a shared chat (docs/app-protocol.md, "Notes between people").
final class NoteTests: XCTestCase {
    let ana = WireNotePerson(name: "ana", display_name: "Ana", me: nil)
    let bob = WireNotePerson(name: "bob", display_name: "Bob", me: nil)
    let bobRay = WireNotePerson(name: "bobray", display_name: "Bob Ray", me: nil)

    func note(by: [String: JSON] = ["name": "ana", "display_name": "Ana"], mentions: [JSON]) -> JSON {
        [
            "id": "n1", "topic": "t2", "from": "owner", "ts": 1_000, "kind": "text", "format": "plain",
            "text": "@Georgi the keys are under the mat", "note": ["by": .object(by), "mentions": .array(mentions)],
        ]
    }

    func testANoteIsReadFromTheWireWithoutDelivery() throws {
        let message = try XCTUnwrap(Message(json: note(mentions: [["name": "georgi", "display_name": "Georgi", "me": true]])))
        XCTAssertEqual(message.note?.by.display_name, "Ana")
        XCTAssertNil(message.delivery)
        XCTAssertTrue(message.mentionsMe)
        XCTAssertEqual(message.note?.heading, "Ana to you")
    }

    func testTheEngineUnpacksANoteAndKeepsItAcrossSaving() throws {
        var state = ChatState()
        _ = state.apply(["type": "message", "seq": 1, "message": note(mentions: [["name": "georgi", "display_name": "Georgi", "me": true]])])
        let message = try XCTUnwrap(state.messages["t2"]?.first)
        XCTAssertEqual(message.note, WireNote(by: WireNotePerson(name: "ana", display_name: "Ana", me: nil),
                                              mentions: [WireNotePerson(name: "georgi", display_name: "Georgi", me: true)]))
        XCTAssertNil(message.delivery)
        XCTAssertFalse(message.isOwn, "a note is not among the owner's own messages")
        XCTAssertFalse(message.offersSendAgain)
        XCTAssertEqual(message.text, "@Georgi the keys are under the mat")
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.messages["t2"]?.first?.note, message.note)
        // An ordinary message has none.
        _ = state.apply(["type": "message", "seq": 2, "message": ["id": "2", "topic": "t2", "from": "agent", "ts": 2_000, "kind": "text", "format": "plain", "text": "Done"]])
        let done = try XCTUnwrap(state.messages["t2"]?.first { $0.id == "2" })
        XCTAssertNil(done.note)
    }

    func testMyOwnNoteIsHeadedYou() throws {
        let message = try XCTUnwrap(Message(json: note(by: ["name": "georgi", "display_name": "Georgi", "me": true],
                                                       mentions: [["name": "bob", "display_name": "Bob"], ["name": "cara", "display_name": "Cara"]])))
        XCTAssertEqual(message.note?.heading, "You to Bob and Cara")
        XCTAssertFalse(message.mentionsMe)
    }

    func testPeopleAreListedFirstAndMatchTheWordTyped() {
        let agent = Mention.agent(topic: "t1", name: "Refactor", project: "atlas", provider: "claude")
        let task = Mention.task(PersonalTask(id: "task_1", hash: "h", title: "Book a table", projectIds: []))
        let listed = Mention.listed(people: [ana, bob], others: [agent, task], term: "")
        XCTAssertEqual(listed.map(\.name), ["Ana", "Bob", "Refactor", "Book a table"])
        XCTAssertEqual(listed.first?.kind, .person)
        XCTAssertEqual(listed.first?.id, "ana")
        XCTAssertEqual(Mention.listed(people: [ana, bob], others: [agent, task], term: "b").map(\.name), ["Bob", "Book a table"])
        XCTAssertEqual(Mention.listed(people: [], others: [agent], term: "").map(\.name), ["Refactor"], "outside a shared chat, as before")
        XCTAssertEqual(Mention.listed(people: [ana, bob], others: [agent, task], term: "", limit: 3).count, 3)
        XCTAssertEqual(Mention.person(ana).inserted(into: "hi @a"), "hi @Ana ")
    }

    func testADraftNamingAPersonIsANote() {
        let people = [bob, bobRay, ana]
        XCTAssertEqual(Mention.peopleNamed("@Bob Ray and @Ana, look", people: people).map(\.name), ["bobray", "ana"])
        XCTAssertEqual(Mention.peopleNamed("@Bob look", people: people).map(\.name), ["bob"])
        XCTAssertEqual(Mention.peopleNamed("@Bobby look", people: people), [])
        XCTAssertEqual(Mention.peopleNamed("mail ana@x.com", people: people), [])
        XCTAssertEqual(Mention.peopleNamed("@Ana", people: []), [])
        XCTAssertEqual(Mention.noteWarning, "Only people see this; the agent won't.")
    }

    func testAPersonAddsNoReferenceForTheAgent() {
        let agent = Mention.agent(topic: "t1", name: "Refactor", project: nil, provider: nil)
        XCTAssertEqual(Mention.references("@Ana and @Refactor", mentions: [Mention.person(ana), agent]), [["kind": "agent", "id": "t1"]])
    }

    func testNotesAreAReadToAskAgainAndTheirResultsReachTheApp() {
        XCTAssertTrue(RequestRetry.isRead(kind: "notes", action: "people"))
        XCTAssertFalse(RequestRetry.isRead(kind: "notes", action: "add"))
        // Through the engine, which passes the results it holds nothing of.
        var state = ChatState()
        let effects = state.apply([
            "type": "notes_result", "request": "r1", "action": "people", "ok": true,
            "value": ["topic": "t2", "people": [["name": "ana", "display_name": "Ana"]]],
        ])
        guard case .result(let result) = effects.first else { return XCTFail("no result") }
        XCTAssertEqual(result.request, "r1")
        XCTAssertEqual(result.value["people"].array?.count, 1)
        let failed = state.apply(["type": "notes_result", "request": "r2", "action": "add", "ok": false, "message": "Bob no longer sees this chat"])
        guard case .result(let refused) = failed.first else { return XCTFail("no result") }
        XCTAssertFalse(refused.ok)
        XCTAssertEqual(refused.message, "Bob no longer sees this chat")
    }
}
