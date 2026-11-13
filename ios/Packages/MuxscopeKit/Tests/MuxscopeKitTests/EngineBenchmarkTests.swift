import Foundation
import XCTest
@testable import MuxscopeKit

/// What AppModel pays per frame and per reload with 30,000 messages held
/// (150 chats x 200): each frame applied in place by the one chat engine, and
/// only the chats it reports changed brought up to date. Set MUXSCOPE_BENCHMARK=1
/// and build with `-c release -Xswiftc -enable-testing`.
final class EngineBenchmarkTests: XCTestCase {
    override func setUpWithError() throws {
        guard ProcessInfo.processInfo.environment["MUXSCOPE_BENCHMARK"] != nil else { throw XCTSkip("MUXSCOPE_BENCHMARK") }
    }

    /// One frame as AppModel handles it, with the feeds and listing it brings up to date.
    func handle(_ state: inout ChatState, _ text: String, listing: inout Listing) {
        let frame = try! JSON.parse(text)
        let changes = state.applying(frame, text: text).changes
        for key in changes.chats { _ = state.messages[key] }
        if !changes.topics.isEmpty || !changes.chats.isEmpty {
            let next = Listing(state)
            if next != listing { listing = next }
        }
    }

    func testReloadAndFrames() throws {
        let text = Bench.snapshot(chats: 150, messages: 200)
        let frame = try JSON.parse(text)
        print("benchmark engine snapshot: \(text.utf8.count / 1024) KiB, 30,000 messages")
        Bench.time("engine reload: snapshot of 30,000 messages into an empty state", runs: 3) {
            var state = ChatState()
            _ = state.applying(frame, text: text)
        }
        var held = ChatState()
        _ = held.apply(frame)
        let again = try JSON.parse(Bench.snapshot(chats: 150, messages: 200, epoch: "e2"))
        // As AppModel and its storage do: in place, and the engine's own saved form.
        do {
            var state = ChatState()
            _ = state.applying(frame, text: text)
            let againText = again.serialized()
            Bench.time("engine reconnect: snapshot over 30,000 held", runs: 1) { _ = state.applying(again, text: againText) }
        }
        var meta = "", chats: [String: String] = [:]
        Bench.time("engine save: encode 30,000 held", runs: 3) {
            meta = held.savedMeta()
            chats = Dictionary(uniqueKeysWithValues: held.messages.keys.map { ($0, held.savedChat($0)) })
        }
        Bench.time("engine launch: decode 30,000 saved", runs: 3) { _ = ChatState(meta: meta, chats: chats) }
        var state = held
        var listing = Listing(state)
        var seq = 2000
        let id = 7 * 10_000 + 199
        func edit(responses: Int, seq: Int) -> String {
            var words = Bench.Words(seed: UInt64(responses))
            let parts = (0..<responses).map { _ in JSON.string(words.sentence(55)) }
            let frame: JSON = [
                "type": "edit", "seq": .number(Double(seq)),
                "message": [
                    "id": .string(String(id)), "topic": "t7", "from": "agent", "ts": .number(1_800_000_000_000),
                    "kind": "text", "format": "progress", "text": "Working", "responses": .array(parts),
                    "thinking": [0], "same": .array((0..<responses).map { .string("p\(id)-\($0)") }),
                    "plan": [
                        "title": "Plan", "done": 1, "total": 3,
                        "phases": [["name": "Work", "items": [["text": "Read", "status": "done"], ["text": "Fix", "status": "active"]]]],
                    ],
                ],
            ]
            return frame.serialized()
        }
        for responses in [1, 10, 30] {
            let edits = (0..<200).map { _ -> String in
                seq += 1
                return edit(responses: responses, seq: seq)
            }
            let ms = Bench.time("engine streaming edit, \(responses) responses, 200 edits", runs: 1) {
                for edit in edits { handle(&state, edit, listing: &listing) }
            }
            XCTAssertEqual(state.find("t7", id: String(id))?.responses?.count, responses)
            print(String(format: "benchmark engine   per edit: %.3f ms", ms / 200))
        }
        let topics = (0..<50).map { i -> String in
            seq += 1
            return Bench.topicEvent(7, tools: 1 + i % 3, seq: seq)
        }
        let ms = Bench.time("engine topic event (tools), 50 events", runs: 1) {
            for event in topics { handle(&state, event, listing: &listing) }
        }
        print(String(format: "benchmark engine   per topic event: %.3f ms", ms / 50))
    }
}
