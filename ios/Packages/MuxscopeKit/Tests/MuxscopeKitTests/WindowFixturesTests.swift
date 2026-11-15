import Foundation
import XCTest
@testable import MuxscopeKit

/// Replays fixtures/kit/window.json: how many of a chat's messages its
/// newest rows take, as the kit's rows count them.
final class WindowFixturesTests: XCTestCase {
    func testTheWindowCountsRowsNotMessages() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/window.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        // As the engine reports them, with what the kit works out of each.
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [], "topics": [], "root_read": "0", "queues": [],
            "features": ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900],
            "messages": fixture["messages"],
        ])
        let messages = state.messages[ChatState.rootKey] ?? []
        XCTAssertEqual(messages.count, 64)
        let windows = fixture["windows"].array ?? []
        XCTAssertFalse(windows.isEmpty)
        for case_ in windows {
            let start = state.rows(nil, RowsOptions(
                rows: case_["rows"].int ?? -1, showThinking: case_["showThinking"].bool ?? true,
                showToolCalls: true, foldResponses: case_["folding"].bool ?? true)).start
            XCTAssertEqual(start, case_["start"].int, "\(case_)")
        }
        let counts = fixture["counts"].array ?? []
        XCTAssertFalse(counts.isEmpty)
        for case_ in counts {
            let count = state.rowCount(nil, from: case_["from"].int ?? -1, RowsOptions(
                rows: 0, showThinking: case_["showThinking"].bool ?? true,
                showToolCalls: true, foldResponses: case_["folding"].bool ?? true))
            XCTAssertEqual(count, case_["count"].int, "\(case_)")
        }
    }
}
