import Foundation
import XCTest

@testable import MuxscopeKit

/// A running turn's `progress` events, against the full edits they stand for.
final class ProgressTests: XCTestCase {
    /// Revisions are clock-based IDs below 2^53, only ever compared: the tests'
    /// small numbers ride on one.
    static let clock: Double = 1_793_000_000_123_000

    func turn(_ rev: Int, _ responses: [String], plan: JSON? = nil, links: [String] = [], thinking: [Int] = []) -> JSON {
        var message: [String: JSON] = [
            "id": "102", "topic": "t1", "from": "agent", "ts": 1_000, "kind": "text", "text": "", "format": "progress",
            "responses": .array(responses.map(JSON.string)), "same": .array(responses.map { .string("k-\($0)") }),
        ]
        if rev > 0 { message["rev"] = .number(Self.clock + Double(rev)) }
        if let plan { message["plan"] = plan }
        if !links.isEmpty { message["links"] = .array(links.map(JSON.string)) }
        if !thinking.isEmpty { message["thinking"] = .array(thinking.map { .number(Double($0)) }) }
        return .object(message)
    }

    func delta(_ seq: Int, base: Int, rev: Int, from: Int, _ responses: [String], fields: [String: JSON] = [:]) -> JSON {
        var event: [String: JSON] = [
            "type": "progress", "seq": .number(Double(seq)), "topic": "t1", "id": "102", "base": .number(Self.clock + Double(base)),
            "rev": .number(Self.clock + Double(rev)), "from": .number(Double(from)), "responses": .array(responses.map(JSON.string)),
            "same": .array(responses.map { .string("k-\($0)") }), "edited": .number(Double(5_000 + seq)),
            "plan_unchanged": true,
        ]
        for (key, value) in fields { event[key] = value }
        return .object(event)
    }

    let plan: JSON = ["title": "Fix", "done": 1, "total": 2, "phases": [["name": "Work", "items": [["text": "Find", "status": "done"]]]]]

    func state(_ message: JSON) -> ChatState {
        var state = ChatState()
        _ = state.apply(["type": "snapshot", "epoch": "e", "seq": 10, "groups": [], "topics": [], "messages": [message], "root_read": "0", "queues": []])
        return state
    }

    /// What a full edit of the same message would leave, as the engine holds it.
    func edited(_ message: JSON, edited: Int) -> Message {
        var expected = state(message).find("t1", id: "102")!
        expected.edited = Int64(edited)
        return expected
    }

    func testADeltaLeavesWhatAFullEditWould() {
        var state = state(turn(1, ["Looking"]))
        XCTAssertEqual(state.find("t1", id: "102")?.revision, UInt64(Self.clock) + 1)
        // Append.
        XCTAssertEqual(state.apply(delta(11, base: 1, rev: 2, from: 1, ["Found it"])), [])
        XCTAssertEqual(state.find("t1", id: "102"), edited(turn(2, ["Looking", "Found it"]), edited: 5_011))
        // Replace the newest, with a plan.
        _ = state.apply(delta(12, base: 2, rev: 3, from: 1, ["Found it in app.rs"], fields: ["plan_unchanged": false, "plan": plan]))
        XCTAssertEqual(
            state.find("t1", id: "102"), edited(turn(3, ["Looking", "Found it in app.rs"], plan: plan), edited: 5_012))
        // The plan stays unless the event changes it; thinking and links come whole.
        _ = state.apply(delta(13, base: 3, rev: 4, from: 2, ["Thinking"], fields: ["thinking": [2], "links": ["https://x.dev"]]))
        XCTAssertEqual(
            state.find("t1", id: "102"),
            edited(turn(4, ["Looking", "Found it in app.rs", "Thinking"], plan: plan, links: ["https://x.dev"], thinking: [2]), edited: 5_013))
        // A plan the event leaves out is gone; so are links.
        _ = state.apply(delta(14, base: 4, rev: 5, from: 3, ["Done"], fields: ["plan_unchanged": false]))
        XCTAssertEqual(
            state.find("t1", id: "102"),
            edited(turn(5, ["Looking", "Found it in app.rs", "Thinking", "Done"]), edited: 5_014))
        XCTAssertTrue(state.awaitingCopies == 0)
    }

    func testAnEventThatDoesNotApplyAsksOnceAndHoldsTheRest() {
        var state = state(turn(1, ["Looking"]))
        let before = state.find("t1", id: "102")
        // Revision 2 never came.
        XCTAssertEqual(state.apply(delta(12, base: 2, rev: 3, from: 1, ["b"])), [.getMessage(topic: "t1", id: "102")])
        XCTAssertEqual(state.find("t1", id: "102"), before)
        XCTAssertEqual(state.apply(delta(13, base: 3, rev: 4, from: 2, ["c"])), [])
        XCTAssertEqual(state.apply(delta(14, base: 4, rev: 5, from: 3, ["d"])), [])
        XCTAssertEqual(state.find("t1", id: "102"), before)
        // The copy at 3: the held events from 3 on apply in order, the one before is dropped.
        _ = state.apply(["type": "message_copy", "topic": "t1", "id": "102", "message": turn(3, ["a", "b"])])
        XCTAssertEqual(state.find("t1", id: "102")?.revision, UInt64(Self.clock) + 5)
        XCTAssertEqual(state.find("t1", id: "102")?.responses, ["a", "b", "c", "d"])
        XCTAssertTrue(state.awaitingCopies == 0)
        // Events now apply as usual.
        _ = state.apply(delta(15, base: 5, rev: 6, from: 4, ["e"]))
        XCTAssertEqual(state.find("t1", id: "102")?.responses, ["a", "b", "c", "d", "e"])
    }

    func testAMessageNotHeldOrOutOfRangeIsAskedFor() {
        var state = state(turn(1, ["Looking"]))
        XCTAssertEqual(state.apply(delta(11, base: 1, rev: 2, from: 3, ["x"])), [.getMessage(topic: "t1", id: "102")])
        var empty = ChatState()
        XCTAssertEqual(empty.apply(delta(11, base: 0, rev: 1, from: 0, ["x"])), [.getMessage(topic: "t1", id: "102")])
        // A copy at a later revision, not the next one: held events still chain by equality.
        // A copy the server no longer has leaves nothing to apply to.
        _ = empty.apply(["type": "message_copy", "topic": "t1", "id": "102"])
        XCTAssertNil(empty.find("t1", id: "102"))
        XCTAssertTrue(empty.awaitingCopies == 0)
    }

    func testAFullEditReplacesAndANewConnectionForgetsWhatWasAskedFor() {
        var state = state(turn(1, ["Looking"]))
        _ = state.apply(delta(12, base: 5, rev: 6, from: 1, ["b"]))
        XCTAssertFalse(state.awaitingCopies == 0)
        _ = state.apply(["type": "edit", "seq": 13, "message": turn(6, ["a", "b"])])
        XCTAssertEqual(state.find("t1", id: "102")?.revision, UInt64(Self.clock) + 6)
        XCTAssertEqual(state.find("t1", id: "102")?.responses, ["a", "b"])
        // The copy asked for on a dropped connection never comes; the welcome forgets it.
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": "13", "device": "d", "features": ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900]])
        XCTAssertTrue(state.awaitingCopies == 0)
        _ = state.apply(delta(14, base: 6, rev: 7, from: 2, ["c"]))
        XCTAssertEqual(state.find("t1", id: "102")?.responses, ["a", "b", "c"])
    }

    /// Revisions are only compared: an event the copy is already at or past
    /// changes nothing and asks for nothing; a copy older than the held one leaves it.
    func testAnEventOrCopyNotAboveTheHeldRevisionChangesNothing() {
        var state = state(turn(5, ["a", "b"]))
        let before = state.find("t1", id: "102")
        XCTAssertEqual(state.apply(delta(11, base: 4, rev: 5, from: 1, ["b"])), [])
        XCTAssertEqual(state.apply(delta(12, base: 2, rev: 3, from: 1, ["x"])), [])
        XCTAssertEqual(state.find("t1", id: "102"), before)
        XCTAssertEqual(state.awaitingCopies, 0)
        // Asked for, then overtaken by a newer full edit: the older copy leaves it.
        XCTAssertEqual(state.apply(delta(13, base: 7, rev: 8, from: 2, ["c"])), [.getMessage(topic: "t1", id: "102")])
        _ = state.apply(["type": "edit", "seq": 14, "message": turn(9, ["a", "b", "c", "d"])])
        _ = state.apply(["type": "message_copy", "topic": "t1", "id": "102", "message": turn(8, ["a", "b", "c"])])
        XCTAssertEqual(state.find("t1", id: "102")?.responses, ["a", "b", "c", "d"])
        XCTAssertEqual(state.awaitingCopies, 0)
    }

    /// A live batch may carry one delta per message; applied in order with the rest.
    func testALiveBatchAppliesItsDeltas() {
        var state = state(turn(1, ["a"]))
        let effects = state.apply([
            "type": "events", "seq": 13,
            "events": [delta(11, base: 1, rev: 2, from: 1, ["b"]), ["type": "read", "seq": 12, "topic": "t1", "upto": "0"],
                       delta(13, base: 9, rev: 10, from: 1, ["z"], fields: ["id": "103"])],
        ])
        XCTAssertEqual(state.find("t1", id: "102")?.responses, ["a", "b"])
        XCTAssertEqual(state.seq, 13)
        // A delta for a message not held asks for it, from inside the batch too.
        XCTAssertEqual(effects, [.getMessage(topic: "t1", id: "103")])
    }

    /// A new connection forgets copies asked for on the last, after a snapshot as after a welcome.
    func testASnapshotForgetsWhatWasAskedFor() {
        var state = state(turn(1, ["a"]))
        _ = state.apply(delta(12, base: 5, rev: 6, from: 1, ["b"]))
        XCTAssertEqual(state.awaitingCopies, 1)
        _ = state.apply(["type": "snapshot", "epoch": "e2", "seq": 3, "groups": [], "topics": [], "messages": [turn(6, ["a", "b"])], "root_read": "0", "queues": []])
        XCTAssertEqual(state.awaitingCopies, 0)
        _ = state.apply(delta(4, base: 6, rev: 7, from: 2, ["c"]))
        XCTAssertEqual(state.find("t1", id: "102")?.responses, ["a", "b", "c"])
    }

    func testARevisionIsSavedWithItsMessage() throws {
        let state = state(turn(4, ["a"]))
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.find("t1", id: "102")?.revision, UInt64(Self.clock) + 4)
        XCTAssertTrue(saved.awaitingCopies == 0)
    }

    /// A live turn's keys retire the transcript's copies of the same responses, as a full edit's do.
    func testADeltasKeysRetireHistoryCopiesAsAnEditsDo() {
        var state = state(turn(1, ["Looking"]))
        var copy = Message(id: "50", topic: "t1", from: .agent, ts: 900, text: "Found it", history: true)
        copy.same = ["k-Found it"]
        state.upsert(copy)
        _ = state.apply(delta(11, base: 1, rev: 2, from: 1, ["Found it"]))
        XCTAssertNil(state.find("t1", id: "50"))
    }
}
