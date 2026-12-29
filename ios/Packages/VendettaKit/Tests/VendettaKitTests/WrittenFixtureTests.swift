import Foundation
import XCTest
@testable import VendettaKit

/// Replays fixtures/kit/written.json through VendettaKit's ChatState and LogBook:
/// asking (`liveTextFrame`), growing `reply_text` blocks, becoming their row under the same ID,
/// taken-back blocks, and `unlinked()`.
final class WrittenFixtureTests: XCTestCase {
    private func fixture() throws -> JSON {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/written.json").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8))
    }

    func testWrittenFixtureReplay() throws {
        let root = try fixture()
        let steps = try XCTUnwrap(root["steps"].array)
        XCTAssertFalse(steps.isEmpty)

        var state = ChatState()
        let snapshot: JSON = [
            "type": "snapshot",
            "epoch": "e1",
            "seq": 1,
            "device": "d1",
            "features": ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 0, "live_text": true],
            "groups": [],
            "topics": [[
                "id": "t1",
                "title": "Agent",
                "state": "running",
                "group": "g",
                "master": false,
                "manager": false,
                "read": "0",
                "created_ms": 1_000,
                "muted": false,
                "kept": false,
                "ephemeral": false,
                "reload_pending": false,
                "log": ["worker": "w1", "chat": "c"],
            ]],
            "messages": [],
            "lines": [[
                "topic": "t1",
                "active_ms": 1_000,
                "unread": 0,
                "read_n": 0,
                "newest_n": 1,
                "log_chat": "c",
            ]],
            "root_read": "0",
            "queues": [],
        ]
        _ = state.applying(snapshot)

        // Asking: liveTextFrame returns the wire frame for a topic or none.
        let wantTopic: JSON = ["type": "live_text", "topic": "t1"]
        let wantNone: JSON = ["type": "live_text"]
        XCTAssertEqual(state.liveTextFrame("t1"), wantTopic)
        XCTAssertEqual(state.liveTextFrame(nil), wantNone)

        let name = LogName(worker: "w1", chat: "c")
        let book = LogBook(saved: "")
        book.connected()
        book.open(name)
        var rev = 0

        for step in steps {
            let what = step["what"].string ?? ""
            if let rows = step["rows"].array {
                rev += 1
                let at: JSON = ["epoch": "e1", "rev": .number(Double(rev)), "seen": .number(Double(rev))]
                let computers: JSON = ["computers": [["worker": "w1", "name": "desk", "at": at]]]
                let page: JSON = ["rows": .array(rows), "more": false, "at": at]
                let changes: JSON = ["rows": .array(rows), "chats": [], "gone": [], "at": at]
                let answerAsks = {
                    for ask in book.asks() {
                        if ask.action == "computers" {
                            _ = book.answered(ask.id, computers)
                        } else if ask.action == "page" {
                            _ = book.answered(ask.id, page)
                        } else if ask.action == "changes" {
                            _ = book.answered(ask.id, changes)
                        }
                    }
                }
                book.connected()
                answerAsks()
                book.told("w1")
                answerAsks()
            } else if step["frame"].object != nil {
                _ = state.applying(step["frame"])
            } else if step["unlinked"].bool == true {
                state.unlinked()
            }

            _ = book.live(name, topic: "t1", in: state, draws: true, online: true, now: Date(timeIntervalSince1970: 5), moment: { _ in "" })
            let drawn = state.rows("t1", RowsOptions(rows: 60, showThinking: true, showToolCalls: true, running: true))
            let expected = try XCTUnwrap(step["draws"].array)
            XCTAssertEqual(drawn.shown.count, expected.count, what)
            for (actual, want) in zip(drawn.shown, expected) {
                XCTAssertEqual(actual.id, want["id"].string, what)
                XCTAssertEqual(actual.text, want["text"].string, what)
                XCTAssertEqual(actual.writing, want["writing"].bool == true, what)
            }
        }
    }
}
