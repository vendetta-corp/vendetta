import Foundation
import XCTest

@testable import MuxscopeKit

final class ReloadPendingTests: XCTestCase {
    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "api", "state": "running", "group": "g", "master": false, "manager": false, "read": "0",
            "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    func chat(_ fields: [String: JSON] = [:]) -> Topic { Topic(wire: try! topic(fields).decode(WireTopic.self)) }

    func testAChatCarriesItsPendingReload() {
        XCTAssertTrue(chat(["reload_pending": true]).reloadPending)
        XCTAssertFalse(chat(["reload_pending": false]).reloadPending)
        // Always sent, as `muted` and `kept` are: without it a topic is unreadable.
        var missing = topic()
        if case .object(var fields) = missing { fields["reload_pending"] = nil; missing = .object(fields) }
        XCTAssertNil(try? missing.decode(WireTopic.self))
    }

    func testATopicEventSetsAndClearsIt() {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["reload_pending": true])])
        XCTAssertEqual(state.topics["t1"]?.reloadPending, true)
        // The lists show it: the listing drops only tool calls.
        XCTAssertEqual(Listing(state).topics["t1"]?.reloadPending, true)
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic(["state": "idle", "reload_pending": false])])
        XCTAssertEqual(state.topics["t1"]?.reloadPending, false)
    }

    func testItIsLiveStateNeverSaved() throws {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["reload_pending": true])])
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.reloadPending, false)
        XCTAssertEqual(saved.topics["t1"]?.title, "api")
    }
}
