import Foundation
import XCTest

@testable import VendettaKit

final class OriginTests: XCTestCase {
    func owner(_ fields: [String: JSON] = [:]) -> JSON {
        var message: [String: JSON] = [
            "id": "1", "topic": "t2", "from": "owner", "ts": 1_000, "kind": "text", "format": "markdown",
            "text": "**Members:** see [the findings](vendetta://conversation/abc#a1)",
        ]
        for (key, value) in fields { message[key] = value }
        return .object(message)
    }

    func testAPromptSomeoneElseSentCarriesItsSenderAndIsNeverTracked() throws {
        let update = try XCTUnwrap(Message(json: owner(["origin": ["kind": "worker", "name": "Team update"], "receipt": "waiting"])))
        XCTAssertEqual(update.origin, WireOrigin(kind: .worker, name: "Team update", topic: nil, via: nil))
        XCTAssertNil(update.delivery)
        XCTAssertNil(update.receipt)
        let brief = try XCTUnwrap(Message(json: owner(["origin": ["kind": "agent", "name": "Release lead", "topic": "t-lead"]])))
        XCTAssertEqual(brief.origin, WireOrigin(kind: .agent, name: "Release lead", topic: "t-lead", via: nil))
        // The owner's own prompt is still tracked.
        let mine = try XCTUnwrap(Message(json: owner(["receipt": "waiting"])))
        XCTAssertNil(mine.origin)
        XCTAssertEqual(mine.delivery, .queued)
        XCTAssertEqual(mine.receipt, .waiting)
        // An outcome on someone else's prompt is not the owner's either.
        XCTAssertNil(Message(json: owner(["origin": ["kind": "schedule", "name": "daily"], "outcome": "accepted"]))?.delivery)
    }

    func testOnlyAnOwnerSideMessageWithAKnownKindHasAnOrigin() throws {
        XCTAssertNil(Message(json: owner(["from": "agent", "origin": ["kind": "worker"]]))?.origin)
        XCTAssertEqual(Message(json: owner(["origin": ["kind": "schedule", "name": "  "]]))?.origin, WireOrigin(kind: .schedule, name: nil, topic: nil, via: nil))
        XCTAssertEqual(Message(json: owner(["origin": ["kind": "agent", "name": "A", "topic": ""]]))?.origin?.topic, nil)
        // A kind this app does not know yet leaves the message, as the owner's.
        let unknown = try XCTUnwrap(Message(json: owner(["origin": ["kind": "robot", "name": "R2"]])))
        XCTAssertNil(unknown.origin)
        XCTAssertEqual(unknown.text, "**Members:** see [the findings](vendetta://conversation/abc#a1)")
        XCTAssertNil(Message(json: owner(["ts": "late", "origin": ["kind": "robot"]])))
    }

    func testARootChatAlertOrTimerKeepsWhatSoundedIt() throws {
        let agent: [String: JSON] = ["from": "agent", "topic": .null, "format": "plain", "text": "Print done"]
        func read(_ fields: [String: JSON]) -> Message? { Message(json: owner(agent.merging(fields) { $1 })) }
        let alert = try XCTUnwrap(read(["alert": "bell", "origin": ["kind": "process", "name": "bambu-watch-p1p", "topic": "t9"]]))
        XCTAssertEqual(alert.origin, WireOrigin(kind: .process, name: "bambu-watch-p1p", topic: nil, via: nil))
        let timer = try XCTUnwrap(read([
            "timer": ["id": "t", "ends_ms": 2_000, "state": "running"], "origin": ["kind": "plugin", "name": " "],
        ]))
        XCTAssertEqual(timer.origin, WireOrigin(kind: .plugin, name: nil, topic: nil, via: nil))
        // Only an alert or timer, and only a process's or plugin's.
        XCTAssertNil(read(["origin": ["kind": "process", "name": "x"]])?.origin)
        XCTAssertNil(read(["alert": "bell", "origin": ["kind": "agent", "name": "Coach", "topic": "t9"]])?.origin)
        XCTAssertTrue(WireOrigin(kind: .process, name: "bambu-watch-p1p", topic: nil, via: nil).label == ("From bambu-watch-p1p", nil))
    }

    func testCardsAreLabeledWithTheirSender() {
        XCTAssertTrue(WireOrigin(kind: .worker, name: "Team update", topic: nil, via: nil).label == ("Team update", nil))
        XCTAssertTrue(WireOrigin(kind: .worker, name: nil, topic: nil, via: nil).label == ("Vendetta", nil))
        XCTAssertTrue(WireOrigin(kind: .agent, name: "Review agent", topic: "t9", via: nil).label == ("From", "Review agent"))
        XCTAssertTrue(WireOrigin(kind: .agent, name: nil, topic: nil, via: nil).label == ("From another agent", nil))
        XCTAssertTrue(WireOrigin(kind: .schedule, name: "daily-seo", topic: nil, via: nil).label == ("Schedule", "daily-seo"))
        XCTAssertTrue(WireOrigin(kind: .schedule, name: nil, topic: nil, via: nil).label == ("Schedule", nil))
        XCTAssertTrue(WireOrigin(kind: .dictation, name: "x", topic: nil, via: nil).label == ("Dictation", nil))
        XCTAssertTrue(WireOrigin(kind: .plugin, name: "Changes", topic: nil, via: nil).label == ("Changes", nil))
        XCTAssertEqual(WireOrigin(kind: .schedule, name: "daily-seo", topic: nil, via: nil).title, "Schedule daily-seo")
    }

    func testAnOriginSurvivesSavingAndEdits() throws {
        var state = ChatState()
        _ = state.apply(["type": "message", "seq": 1, "message": owner(["origin": ["kind": "worker", "name": "Team update"]])])
        _ = state.apply(["type": "edit", "seq": 2, "message": owner(["text": "edited", "origin": ["kind": "worker", "name": "Team update"]])])
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.messages["t2"]?.first?.origin?.name, "Team update")
        XCTAssertEqual(saved.messages["t2"]?.first?.text, "edited")
        XCTAssertNil(saved.messages["t2"]?.first?.delivery)
        // Never unread: it is not the agent's.
        XCTAssertEqual(state.unread("t2"), 0)
    }
}
