import Foundation
import XCTest
@testable import MuxscopeKit

/// Reads fixtures/speakable.json, which the server's own narration derived,
/// so the phone reads a reply aloud as the server's voice would.
final class SpeakableTests: XCTestCase {
    func testReadsAloudAsTheServerDoes() throws {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().appendingPathComponent("../../../../../fixtures/speakable.json").standardized
        let cases = try JSON.parse(String(contentsOf: url, encoding: .utf8)).array ?? []
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let text = item["text"].string ?? ""
            XCTAssertEqual(Speakable.text(text), item["spoken"].string, "for \(text.debugDescription)")
        }
    }

    func testOnlyAgentTextReadsAloudAndEachResponseOfATurn() {
        var message = Message(id: "1", topic: "t", from: .agent, ts: 0, kind: .text, text: "Done **now**")
        XCTAssertEqual(message.spokenText, "Done now.")
        message.format = .progress
        message.responses = ["> thinking", "See https://a.dev/x", "Done"]
        XCTAssertEqual(message.spokenText, "See link. Done.")
        message.from = .owner
        XCTAssertEqual(message.spokenText, "")
    }
}
