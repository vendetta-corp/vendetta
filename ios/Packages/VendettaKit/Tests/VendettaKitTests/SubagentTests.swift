import Foundation
import XCTest

@testable import VendettaKit

final class SubagentTests: XCTestCase {
    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "api", "state": "idle", "group": "g", "master": false, "manager": false, "read": "0",
            "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    let working: JSON = [
        [
            "id": "a1", "description": "Find the flake", "status": "running", "kind": "Explore", "model": "claude-sonnet-5-5",
            "started_ms": 1_700_000_000_000, "activity": "Reading tests",
            "tools": [["name": "Read", "detail": "a.rs"], ["name": "Bash", "detail": "cargo test", "done": true]],
        ],
        ["id": "a2", "description": "Plan", "status": "waiting"],
    ]

    func testAWireTopicCarriesItsSubagents() throws {
        let chat = Topic(wire: try topic(["subagents": working]).decode(WireTopic.self))
        XCTAssertEqual(chat.subagents.count, 2)
        let first = chat.subagents[0]
        XCTAssertEqual(first.description, "Find the flake")
        XCTAssertEqual(first.kind, "Explore")
        XCTAssertEqual(first.model, "claude-sonnet-5-5")
        XCTAssertEqual(first.activity, "Reading tests")
        XCTAssertEqual(first.started, Date(timeIntervalSince1970: 1_700_000_000))
        // The newest call in flight, not the done one after it.
        XCTAssertEqual(first.currentTool, ToolCall(name: "Read", detail: "a.rs"))
        XCTAssertEqual(chat.subagents[1].status, .waiting)
        XCTAssertNil(chat.subagents[1].currentTool)
        XCTAssertEqual(Topic(wire: try topic().decode(WireTopic.self)).subagents, [])
    }

    func testTheEngineCarriesThemLiveWhateverTheStateAndNeverSavesThem() throws {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["subagents": working])])
        XCTAssertEqual(state.topics["t1"]?.subagents.map(\.id), ["a1", "a2"])
        XCTAssertEqual(state.topics["t1"]?.subagents.first?.tools.count, 2)
        // The lists leave them out, as they do tool calls.
        XCTAssertEqual(Listing(state).topics["t1"]?.subagents, [])
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.subagents, [])
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic()])
        XCTAssertEqual(state.topics["t1"]?.subagents, [])
    }
}
