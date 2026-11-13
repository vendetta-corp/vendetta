import Foundation
import XCTest
@testable import MuxscopeKit

/// What a message reads aloud; KitFixturesTests replays the kit's cases.
final class SpeakableTests: XCTestCase {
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
