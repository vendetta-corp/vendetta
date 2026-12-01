import Foundation
import XCTest

@testable import VendettaKit

/// An agent at its provider's usage limit: its own state with its reset time.
final class LimitedTests: XCTestCase {
    let hour: Int64 = 3_600_000

    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "api", "state": "limited", "group": "g", "master": false, "manager": false, "read": "0",
            "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    func chat(_ fields: [String: JSON] = [:]) -> Topic { Topic(wire: try! topic(fields).decode(WireTopic.self)) }

    func testATopicReadFromTheWireKeepsLimitedAndItsResetTime() {
        let limited = chat(["limit_resets_ms": 7_200_000])
        XCTAssertEqual(limited.state, .limited)
        XCTAssertEqual(limited.limitResetsMs, 7_200_000)
        XCTAssertEqual(limited.state.label, "Usage limit")
        XCTAssertNil(chat().limitResetsMs)
        // Only while limited.
        XCTAssertNil(chat(["state": "idle", "limit_resets_ms": 7_200_000]).limitResetsMs)
    }

    func testATopicEventCarriesItThroughTheKitAndItIsNeverSaved() throws {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["limit_resets_ms": 7_200_000])])
        XCTAssertEqual(state.topics["t1"]?.state, .limited)
        XCTAssertEqual(state.topics["t1"]?.limitResetsMs, 7_200_000)
        XCTAssertEqual(Listing(state).topics["t1"]?.limitResetsMs, 7_200_000)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.state, .limited)
        XCTAssertNil(saved.topics["t1"]?.limitResetsMs)
        // Past its reset the worker reads it idle, and the time goes.
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic(["state": "idle"])])
        XCTAssertEqual(state.topics["t1"]?.state, .idle)
        XCTAssertNil(state.topics["t1"]?.limitResetsMs)
    }

    func testItNeitherNeedsTheOwnerNorWorksAndSimpleModeKeepsIt() {
        XCTAssertFalse(AgentState.limited.needsAttention)
        XCTAssertFalse(AgentState.limited.working)
        XCTAssertEqual(AgentState.limited.own, .limited)
        XCTAssertEqual(SimpleState.shown(.limited), .limited)
        XCTAssertFalse(SimpleState.working(state: .limited, messages: [], now: Date()))
    }

    func testItSortsAfterWorkAndBeforeIdle() {
        XCTAssertLessThan(ChatState.priority(.running), ChatState.priority(.limited))
        XCTAssertLessThan(ChatState.priority(.limited), ChatState.priority(.idle))
        let order = ProjectSummary.order
        XCTAssertLessThan(order.firstIndex(of: .teamWorking)!, order.firstIndex(of: .limited)!)
        XCTAssertLessThan(order.firstIndex(of: .limited)!, order.firstIndex(of: .idle)!)
    }

    func testItsRowSaysWhenItResets() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        let nowMs: Int64 = 1_000_000_000
        XCTAssertEqual(limitedLine(nowMs + 2 * hour + 10 * 60_000, now: now), "Usage limit · Resets in 2h 10m")
        XCTAssertEqual(limitedLine(nowMs + 30 * 60_000, now: now), "Usage limit · Resets in 30m")
        XCTAssertEqual(limitedLine(nowMs - 60_000, now: now), "Usage limit · Resets soon")
        XCTAssertEqual(limitedLine(nil, now: now), "Usage limit")
        XCTAssertNil(limitResets(nil, now: now))
    }
}
