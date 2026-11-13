import Foundation
import XCTest
@testable import MuxscopeKit

/// Replays fixtures/kit/window.json: how many of a chat's messages its
/// newest rows take, by the rule web/src/kit/models.ts windowStart follows too.
final class WindowFixturesTests: XCTestCase {
    func testTheWindowCountsRowsNotMessages() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/window.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let messages = (fixture["messages"].array ?? []).compactMap(Message.init(json:))
        XCTAssertEqual(messages.count, 64)
        let windows = fixture["windows"].array ?? []
        XCTAssertFalse(windows.isEmpty)
        for case_ in windows {
            let start = Message.windowStart(
                messages, rows: case_["rows"].int ?? -1, showThinking: case_["showThinking"].bool ?? true,
                showToolCalls: true, folding: case_["folding"].bool ?? true)
            XCTAssertEqual(start, case_["start"].int, "\(case_)")
        }
        let counts = fixture["counts"].array ?? []
        XCTAssertFalse(counts.isEmpty)
        for case_ in counts {
            let count = Message.rowCount(
                messages, from: case_["from"].int ?? -1, showThinking: case_["showThinking"].bool ?? true,
                showToolCalls: true, folding: case_["folding"].bool ?? true)
            XCTAssertEqual(count, case_["count"].int, "\(case_)")
        }
    }
}
